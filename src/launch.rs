//! Lanzar programas externos: abrir un fichero con su aplicación y abrir una terminal en una
//! carpeta. Sin GPUI: devuelve el error para que la UI lo cuente.

use std::{
    ffi::OsString,
    io,
    path::Path,
    process::{Command, Stdio},
};

use crate::keymap::Platform;

/// Terminales conocidas, en orden de preferencia si `$TERMINAL` no dice otra cosa.
/// `xdg-terminal-exec` es el lanzador estándar de freedesktop: respeta la terminal elegida.
const TERMINALS: &[&str] = &[
    "xdg-terminal-exec",
    "ghostty",
    "ptyxis",
    "kgx",
    "gnome-terminal",
    "konsole",
    "xfce4-terminal",
    "foot",
    "alacritty",
    "kitty",
    "wezterm",
    "xterm",
];

/// Abre `path` con la aplicación por defecto (`xdg-open` / `open`) y espera a que el lanzador
/// termine: bloqueante, llamar desde un hilo propio. Falla si el lanzador no existe o acaba con
/// error (p. ej. no hay aplicación para ese tipo de fichero).
pub fn open(path: &Path) -> io::Result<()> {
    let opener = Platform::CURRENT.opener();
    let output = Command::new(opener)
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|error| io::Error::new(error.kind(), format!("{opener}: {error}")))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let detail = stderr.lines().map(str::trim).rfind(|line| !line.is_empty());
    Err(io::Error::other(detail.map_or_else(|| format!("{opener}: {}", output.status), str::to_owned)))
}

/// Pregunta con qué aplicación abrir `path` (portal OpenURI de freedesktop, `ask = true`).
/// Bloqueante: llamar desde un hilo propio. Cancelar el diálogo no es un error.
#[cfg(target_os = "linux")]
pub fn open_with(path: &Path) -> io::Result<()> {
    use ashpd::desktop::{ResponseError, open_uri::OpenFileRequest};
    let file = std::fs::File::open(path)?;
    let result = futures::executor::block_on(async {
        OpenFileRequest::default().ask(true).send_file(&file).await?.response()
    });
    match result {
        Ok(()) | Err(ashpd::Error::Response(ResponseError::Cancelled)) => Ok(()),
        Err(error) => Err(io::Error::other(error.to_string())),
    }
}

/// macOS: abre `path` con la aplicación `app` (un `.app`).
#[cfg(target_os = "macos")]
pub fn open_with_app(app: &Path, path: &Path) -> io::Result<()> {
    let status = std::process::Command::new("open").arg("-a").arg(app).arg(path).status()?;
    if status.success() { Ok(()) } else { Err(io::Error::other(format!("open -a: {status}"))) }
}

/// Terminal a usar: `$TERMINAL` si existe, si no la primera de [`TERMINALS`] que esté en `PATH`.
/// `exists` decide si un programa está instalado (inyectable en los tests).
pub fn pick_terminal(terminal_env: Option<&str>, exists: impl Fn(&str) -> bool) -> Option<Vec<String>> {
    if let Some(words) = terminal_env.map(|value| value.split_whitespace().map(str::to_owned).collect::<Vec<_>>())
        && words.first().is_some_and(|program| exists(program))
    {
        return Some(words);
    }
    TERMINALS.iter().find(|program| exists(program)).map(|program| vec![(*program).to_owned()])
}

/// `program` está en algún directorio de `path_var` (o es una ruta a un ejecutable).
pub fn on_path(program: &str, path_var: Option<&OsString>) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let executable = |path: &Path| path.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
    if program.contains('/') {
        return executable(Path::new(program));
    }
    path_var.is_some_and(|dirs| std::env::split_paths(dirs).any(|dir| executable(&dir.join(program))))
}

/// Abre una terminal en `dir`. No espera a que se cierre: un hilo recoge el proceso.
pub fn terminal(dir: &Path) -> io::Result<()> {
    let mut command = match Platform::CURRENT {
        Platform::Mac => {
            let mut command = Command::new("open");
            command.args(["-a", "Terminal"]).arg(dir);
            command
        }
        Platform::Linux => {
            let path_var = std::env::var_os("PATH");
            let terminal_env = std::env::var("TERMINAL").ok();
            let words = pick_terminal(terminal_env.as_deref(), |program| on_path(program, path_var.as_ref()))
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no terminal found"))?;
            let mut command = Command::new(&words[0]);
            command.args(&words[1..]);
            command
        }
    };
    let mut child = command
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_env_wins_when_installed() {
        let installed = |p: &str| matches!(p, "foot" | "kitty" | "konsole");
        assert_eq!(pick_terminal(Some("kitty --single-instance"), installed), Some(vec!["kitty".into(), "--single-instance".into()]));
        // $TERMINAL apunta a algo que no está: se busca en la lista.
        assert_eq!(pick_terminal(Some("urxvt"), installed), Some(vec!["konsole".into()]));
        assert_eq!(pick_terminal(None, installed), Some(vec!["konsole".into()]));
        assert_eq!(pick_terminal(Some("  "), installed), Some(vec!["konsole".into()]));
        assert_eq!(pick_terminal(None, |_| false), None);
    }

    #[test]
    fn finds_programs_on_path() {
        let dir = std::env::temp_dir().join(format!("fex-launch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let program = dir.join("myterm");
        std::fs::write(&program, "#!/bin/sh\n").unwrap();
        let path_var = Some(std::env::join_paths([&dir]).unwrap());
        assert!(!on_path("myterm", path_var.as_ref()), "sin permiso de ejecución no cuenta");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(on_path("myterm", path_var.as_ref()));
        assert!(on_path(program.to_str().unwrap(), None));
        assert!(!on_path("otro", path_var.as_ref()));
        assert!(!on_path("myterm", None));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn open_reports_a_failing_opener() {
        // `xdg-open` / `open` de una ruta que no existe acaba con error en ambas plataformas.
        if !on_path(Platform::CURRENT.opener(), std::env::var_os("PATH").as_ref()) {
            return;
        }
        assert!(open(Path::new("/nonexistent/fex/file.txt")).is_err());
    }
}
