//! Servidor remoto falso en memoria para los tests. Se comporta como SFTP: creación
//! exclusiva y `rename` que no pisa. Varias sesiones de la misma conexión ven los mismos
//! ficheros.

use std::{
    collections::{BTreeMap, HashMap},
    io::{self, Read, Write},
    sync::{Arc, Mutex},
    time::SystemTime,
};

use super::{RemoteEntry, RemoteFs, RemoteKind};
use crate::ops::Progress;

#[derive(Clone, Debug)]
pub enum Node {
    Dir,
    File(Vec<u8>, SystemTime),
    Link(String),
}

pub type Tree = Arc<Mutex<BTreeMap<String, Node>>>;

static SERVERS: Mutex<Option<HashMap<String, Tree>>> = Mutex::new(None);

/// Crea (o vacía) el servidor falso de la conexión `name`, con la raíz `/` y `/home`.
/// Registra también una conexión con ese nombre.
pub fn server(name: &str) -> Tree {
    let tree: Tree = Arc::new(Mutex::new(BTreeMap::from([("/".into(), Node::Dir), ("/home".into(), Node::Dir)])));
    SERVERS.lock().unwrap().get_or_insert_with(HashMap::new).insert(name.to_owned(), tree.clone());
    let mut connection = super::Connection::new(name, super::Protocol::Sftp);
    connection.host = "fake".into();
    // De una vez dentro del cerrojo: los tests corren en paralelo.
    super::registry(|registry| {
        registry.connections.retain(|c| c.name != name);
        registry.idle.remove(name);
        registry.connections.push(connection);
    });
    tree
}

pub fn open(name: &str) -> Option<Box<dyn RemoteFs>> {
    let tree = SERVERS.lock().unwrap().as_ref()?.get(name)?.clone();
    Some(Box::new(Fake { tree }))
}

pub fn write(tree: &Tree, path: &str, data: &[u8]) {
    tree.lock().unwrap().insert(path.into(), Node::File(data.to_vec(), SystemTime::now()));
}

pub fn mkdir(tree: &Tree, path: &str) {
    tree.lock().unwrap().insert(path.into(), Node::Dir);
}

pub fn read(tree: &Tree, path: &str) -> Option<Vec<u8>> {
    match tree.lock().unwrap().get(path)? {
        Node::File(data, _) => Some(data.clone()),
        _ => None,
    }
}

pub fn exists(tree: &Tree, path: &str) -> bool {
    tree.lock().unwrap().contains_key(path)
}

/// Rutas que hay, en orden (para comprobar que no quedan temporales).
pub fn paths(tree: &Tree) -> Vec<String> {
    tree.lock().unwrap().keys().cloned().collect()
}

struct Fake {
    tree: Tree,
}

fn not_found(path: &str) -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, format!("{path}: no existe"))
}

impl Fake {
    fn parent_is_dir(map: &BTreeMap<String, Node>, path: &str) -> io::Result<()> {
        let parent = super::parent(path).ok_or_else(|| not_found(path))?;
        match map.get(parent) {
            Some(Node::Dir) => Ok(()),
            _ => Err(not_found(parent)),
        }
    }

    fn children<'a>(map: &'a BTreeMap<String, Node>, dir: &str) -> impl Iterator<Item = (&'a String, &'a Node)> {
        let prefix = super::join(dir, "");
        map.iter().filter(move |(path, _)| {
            path.len() > prefix.len() && path.starts_with(&prefix) && !path[prefix.len()..].contains('/')
        })
    }

    fn entry(path: &str, node: &Node, map: &BTreeMap<String, Node>) -> RemoteEntry {
        let (kind, size, modified) = match node {
            Node::Dir => (RemoteKind::Dir, None, None),
            Node::File(data, time) => (RemoteKind::File, Some(data.len() as u64), Some(*time)),
            Node::Link(target) => (RemoteKind::Symlink { to_dir: matches!(map.get(target), Some(Node::Dir)) }, None, None),
        };
        RemoteEntry { name: super::name(path).to_owned(), kind, size, modified }
    }
}

impl RemoteFs for Fake {
    fn home(&mut self) -> io::Result<String> {
        Ok("/home".into())
    }

    fn list(&mut self, dir: &str) -> io::Result<Vec<RemoteEntry>> {
        let map = self.tree.lock().unwrap();
        match map.get(dir) {
            Some(Node::Dir) => {}
            Some(_) => return Err(io::Error::new(io::ErrorKind::NotADirectory, dir.to_owned())),
            None => return Err(not_found(dir)),
        }
        Ok(Self::children(&map, dir).map(|(path, node)| Self::entry(path, node, &map)).collect())
    }

    fn stat(&mut self, path: &str) -> io::Result<Option<RemoteEntry>> {
        let map = self.tree.lock().unwrap();
        Ok(map.get(path).map(|node| Self::entry(path, node, &map)))
    }

    fn mkdir(&mut self, path: &str) -> io::Result<()> {
        let mut map = self.tree.lock().unwrap();
        Self::parent_is_dir(&map, path)?;
        if map.contains_key(path) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        map.insert(path.into(), Node::Dir);
        Ok(())
    }

    fn rmdir(&mut self, path: &str) -> io::Result<()> {
        let mut map = self.tree.lock().unwrap();
        match map.get(path) {
            Some(Node::Dir) if Self::children(&map, path).next().is_none() => {
                map.remove(path);
                Ok(())
            }
            Some(Node::Dir) => Err(io::ErrorKind::DirectoryNotEmpty.into()),
            Some(_) => Err(io::ErrorKind::NotADirectory.into()),
            None => Err(not_found(path)),
        }
    }

    fn remove(&mut self, path: &str) -> io::Result<()> {
        let mut map = self.tree.lock().unwrap();
        match map.get(path) {
            Some(Node::Dir) => Err(io::ErrorKind::IsADirectory.into()),
            Some(_) => {
                map.remove(path);
                Ok(())
            }
            None => Err(not_found(path)),
        }
    }

    fn rename(&mut self, from: &str, to: &str) -> io::Result<()> {
        let mut map = self.tree.lock().unwrap();
        if !map.contains_key(from) {
            return Err(not_found(from));
        }
        if map.contains_key(to) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        Self::parent_is_dir(&map, to)?;
        let prefix = super::join(from, "");
        let moved: Vec<String> = map.keys().filter(|p| *p == from || p.starts_with(&prefix)).cloned().collect();
        for old in moved {
            let node = map.remove(&old).unwrap();
            map.insert(format!("{to}{}", &old[from.len()..]), node);
        }
        Ok(())
    }

    fn read(&mut self, path: &str, sink: &mut dyn Write, progress: Option<&Progress>) -> io::Result<()> {
        let data = match self.tree.lock().unwrap().get(path) {
            Some(Node::File(data, _)) => data.clone(),
            Some(_) => return Err(io::ErrorKind::IsADirectory.into()),
            None => return Err(not_found(path)),
        };
        super::copy_chunks(&mut data.as_slice(), sink, progress).map(drop)
    }

    fn write_new(&mut self, path: &str, source: &mut dyn Read, progress: Option<&Progress>) -> io::Result<()> {
        {
            let mut map = self.tree.lock().unwrap();
            Self::parent_is_dir(&map, path)?;
            if map.contains_key(path) {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            map.insert(path.into(), Node::File(Vec::new(), SystemTime::now()));
        }
        let mut data = Vec::new();
        let result = super::copy_chunks(source, &mut data, progress);
        if let Some(Node::File(stored, _)) = self.tree.lock().unwrap().get_mut(path) {
            *stored = data;
        }
        result.map(drop)
    }

    fn symlink(&mut self, path: &str, target: &str) -> io::Result<()> {
        let mut map = self.tree.lock().unwrap();
        if map.contains_key(path) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        map.insert(path.into(), Node::Link(target.into()));
        Ok(())
    }

    fn read_link(&mut self, path: &str) -> io::Result<String> {
        match self.tree.lock().unwrap().get(path) {
            Some(Node::Link(target)) => Ok(target.clone()),
            _ => Err(io::ErrorKind::InvalidInput.into()),
        }
    }

    fn set_modified(&mut self, path: &str, time: SystemTime) -> io::Result<()> {
        if let Some(Node::File(_, stored)) = self.tree.lock().unwrap().get_mut(path) {
            *stored = time;
        }
        Ok(())
    }

    fn alive(&mut self) -> bool {
        true
    }
}
