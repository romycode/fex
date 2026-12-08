[English](README.md) · **Español**

# fex — explorador de archivos (Rust + GPUI)

> [!WARNING]
> **Proyecto de prueba desarrollado al 100 % por IA.** El código, los iconos, los tests y esta documentación se han desarrollado con asistentes de IA a partir de las indicaciones de una persona. La versión 0.2.0-beta.1 está en fase de validación para uso diario.

Plataformas: **Linux (Wayland y X11)** y **macOS en Apple Silicon (arm64)**. El objetivo de arranque en Linux es **< 200 ms desde exec hasta el primer frame**.

GPUI viene de Zed `main`, fijado al commit `d2a4fb6`. Usa wgpu en Linux y Metal en macOS.

## Qué hace

- **Paleta de comandos** (`Ctrl+K` / `⌘K`): busca y ejecuta cualquier acción disponible, con su atajo.
- Lista virtualizada (`uniform_list`): solo se pintan las filas visibles, aguanta 100k+ entradas.
- La ventana pinta primero y el listado llega después (`background_spawn`).
- El listado no hace `stat`: usa `d_type` vía `file_type()`. Tamaño y fecha llegan en una segunda pasada en background.
- Descarta resultados de navegaciones obsoletas mediante un contador de generación.
- Al subir de nivel, mantiene seleccionado el directorio del que vienes.
- Abre los ficheros con la aplicación predeterminada del sistema y avisa si no se pueden abrir. **Abrir con…** pregunta la aplicación mediante el portal de freedesktop (Linux).
- **Atrás y Adelante** (`Alt+←`/`Alt+→`, `⌘[`/`⌘]` en macOS, o los botones laterales del ratón), con la fila de la que saliste seleccionada al volver.
- **Buscar en la carpeta** (`Ctrl+F` o `/`): el cursor salta a la primera entrada que empieza por lo escrito, o que lo contiene; `↑`/`↓` recorren las coincidencias, `Enter` se queda ahí y `Esc` vuelve a donde estabas.
- **Propiedades** (`Ctrl+I`): tipo, tamaño total y contenido de las carpetas (recorrido en un hilo propio, sin seguir symlinks, que se corta al cerrar), fechas, permisos y propietario.
- **Abrir terminal aquí** (`F4`): usa `$TERMINAL`, `xdg-terminal-exec` o la primera terminal conocida que esté instalada; en macOS, Terminal.
- **Buscar en subcarpetas** (`Ctrl+Shift+F`): busca por nombre bajo la carpeta actual mientras escribes (todas las palabras, sin distinguir mayúsculas). Recorre en anchura, sin seguir symlinks ni salir del disco, en un hilo propio. `Enter` abre la carpeta o va al fichero con él seleccionado. Máximo 2.000 resultados.
- **Arrastrar y soltar**: filas hacia carpetas de la lista o de la barra lateral, archivos desde otras aplicaciones hacia fex y desde fex hacia otras aplicaciones. En el mismo disco mueve y entre discos copia; `Ctrl` fuerza copiar y `Shift` mover (`⌥` y `⌘` en macOS).
- **Papelera** en la barra lateral: lista lo que hay (nombre, carpeta de origen, cuándo), restaura sin sobrescribir y vacía con doble confirmación. En macOS abre `~/.Trash`.
- **Expulsar discos** con el botón de los discos extraíbles (USB, tarjetas o montados por el escritorio en `/media` y `/run/media`; los internos no lo muestran). Prueba `gio mount -e`, después `udisksctl`, `fusermount -u` si es FUSE y `umount`; `diskutil eject` en macOS. Cada intento tiene tiempo límite (60 s para `gio`, que puede pedir permiso; 20 s el resto). No expulsa con una operación de archivos en curso, y si estás dentro del disco vuelve antes a la carpeta personal. Nunca fuerza: con ficheros abiertos falla y lo dice.
- **Copiar ruta** (`Ctrl+Alt+C`) de la selección, o de la carpeta actual desde el menú de una zona vacía.
- **Campos de texto con ratón**: clic coloca el cursor, arrastrar selecciona, doble clic toma la palabra, triple clic todo y `Shift`+clic amplía. Con IME, lo que se compone va subrayado y los candidatos salen bajo el texto. Los textos largos se desplazan para que el cursor siempre se vea.
- **Espacio libre** del disco actual en la barra de estado; se actualiza tras cada operación.
- **Pestañas** (`Ctrl+T`, cerrar con `Ctrl+W` o clic central, cambiar con `Ctrl+Tab` / `Ctrl+RePág`) y **Abrir en una pestaña nueva** para carpetas. Una pestaña de fondo conserva su vista y se refresca al volver a ella.
- **Dos paneles** (`F3`): `Tab` cambia de panel, `Mayús+F5` / `Mayús+F6` copian o mueven la selección al otro panel, y soltar archivos en él los pega ahí. El otro panel se refresca tras cada operación.
- **Nueva ventana** (`Ctrl+N`).
- **Varias operaciones a la vez**, cada una con su progreso y su cancelar. El pie las suma; un clic despliega la lista para parar cualquiera.
- **Vista previa** (`Espacio`): imágenes, el principio de los ficheros de texto (64 KB) o los datos del elemento. Con ella abierta, `↑`/`↓` pasan al siguiente.
- **Vista de iconos** (`Ctrl+2`; lista `Ctrl+1`) y **miniaturas** de imágenes en las dos vistas. Se hacen en segundo plano, tres a la vez, y se guardan en la caché estándar de freedesktop (`~/.cache/thumbnails`): se comparten con Nautilus, Dolphin y demás, y se rehacen si el fichero cambia.
- **Renombrar varios** (`F2` con varios seleccionados): reemplazar texto, numerar con una plantilla (`Vacaciones {n}`, conservando la extensión) o cambiar mayúsculas, con vista previa en vivo. No aplica si algún nombre nuevo choca, así que nunca pisa nada y un solo deshacer los devuelve todos.
- **Permisos** en Propiedades: casillas de leer, escribir y ejecutar para propietario, grupo y otros, que se aplican al momento.
- **Red y dispositivos** (Linux, con GVFS): escribe `smb://servidor/carpeta`, `dav://…`, `mtp://…` y similares en la barra de ruta (`Ctrl+L`) para montarlo y entrar. Lo montado, los teléfonos y las cámaras aparecen en la barra lateral y se pueden expulsar. Todo pasa por la carpeta local de GVFS, así que copiar, deshacer y lo demás funcionan como en local. En macOS, `smb://` y `afp://` se montan con el diálogo del sistema, y `~/Library/CloudStorage` (iCloud, Google Drive, Dropbox, OneDrive…) aparece en la barra lateral.
- **Integración con el escritorio**: `fex FICHERO` o `fex file:///…` abre su carpeta con él seleccionado. En Linux fex sirve `org.freedesktop.FileManager1` (lo que usan Firefox, Chromium y otros para «Mostrar en la carpeta») si ningún otro explorador lo hace ya, y **Usar como explorador predeterminado** en la paleta ejecuta `xdg-mime`. **Abrir con…** también funciona en macOS (eliges la aplicación).
- **Limitado a tu carpeta personal** por defecto: no se puede ir a `/`, `/etc` ni otras carpetas del sistema. Subir de nivel se para en la carpeta personal, las migas empiezan en ella y la barra de ruta rechaza lo que quede fuera, también si se sale por `..` o por un enlace simbólico (se comprueba la ruta real). Siguen accesibles los discos externos (`/media`, `/run/media`, `/mnt`; `/Volumes` en macOS), los montajes de red de GVFS y los servidores SFTP/FTP y S3. Si fex arranca fuera (lanzado desde otra carpeta o con «Mostrar en la carpeta»), abre la carpeta personal y lo avisa. Se quita con **Limitar a la carpeta personal** en la paleta, o `home_only = false` en `prefs`.
- **Recuerda tus preferencias** entre sesiones: ocultos, orden, tema, idioma (solo si lo cambiaste; si no, se detecta del sistema) y tamaño de la ventana o si estaba maximizada. Se guardan en `~/.config/fex/prefs` (`~/Library/Application Support/fex/prefs` en macOS). `--light`, `--dark` y `--lang=` valen solo para esa sesión y no cambian lo guardado.
- Tema claro y oscuro. En modo Auto sigue la apariencia del sistema y cambia en caliente. Se puede forzar con `--light`/`--dark` o con el botón.
- Barra lateral con los directorios habituales del usuario y migas de pan clicables.
- **Carpetas fijadas** en la barra lateral. Fija la carpeta actual con el botón de la chincheta o con `Ctrl+D`. Los accesos se guardan entre sesiones.
- **Discos** muestra los volúmenes montados accesibles desde el explorador y refresca el listado automáticamente.
- Idiomas: español, catalán e inglés. Se detecta de `LC_ALL`/`LC_MESSAGES`/`LANG`/`LANGUAGE`; se fuerza con `--lang=ca|es|en` o se cambia en caliente con `i` o el botón del pie. Son tablas estáticas en `src/i18n.rs`, sin coste de arranque.
- **Refresco automático** con `notify`, debounce de 150 ms y como mucho ~2,5 refrescos/s. Conserva selección y scroll. Si borran el directorio actual, sube al primer ancestro que exista.
- **Operaciones de ficheros**, todas en background y sin bloquear la UI:
  - copiar, cortar y pegar, también en recursivo. Los symlinks se copian como symlinks. Entre sistemas de ficheros distintos, mover = copiar + borrar.
  - si un nombre ya existe en el destino pregunta: **reemplazar** (lo existente va a la papelera; deshacer lo restaura), **omitir**, **mantener ambos** (renombra a `x (2).txt`) o, si es carpeta sobre carpeta, **fusionar**: combina los contenidos y los archivos repetidos se reemplazan (lo anterior a la papelera). Al mover, la carpeta de origen se quita solo si queda vacía. Deshacer lo devuelve todo. En S3 siempre renombra.
  - copia a un directorio temporal y publica el resultado completo mediante un renombrado exclusivo. Los nombres ocupados generan otro nombre, incluso con copias concurrentes.
  - conserva nombres no UTF-8, permisos, fecha de modificación y atributos extendidos de archivos y directorios.
  - al mover entre discos comprueba el origen antes de eliminarlo. Si el borrado falla, informa de la copia completa y de la ruta del origen.
  - muestra bytes copiados, total, porcentaje con barra y tiempo restante (el total se calcula antes de empezar; con origen en S3 solo bytes), y un resumen persistente de los errores. Permite reintentar los elementos fallidos cuyo destino sigue sin publicarse.
  - procesa una operación de archivos cada vez, en un hilo propio, y espera a que termine para permitir cerrar la ventana.
  - se puede cancelar desde el pie de la ventana o la paleta. Lo copiado a medias se descarta y lo pendiente queda para reintentar.
  - papelera del sistema mediante freedesktop en Linux y Foundation en macOS.
  - borrado permanente con confirmación. No sigue symlinks.
  - renombrado en línea: selecciona el nombre sin extensión, como Nautilus.
  - nueva carpeta y nuevo archivo vacío (`Ctrl+Alt+N`), que entran directamente en modo renombrar.
  - **comprimir** la selección en zip (`x.zip`, o `Archivo.zip` si son varios) y **extraer aquí** zip, tar, tar.gz, tar.xz, tar.zst, tar.bz2, 7z, ficheros sueltos `.gz`/`.xz`/`.zst`/`.bz2`, y rar si está instalado `unrar` (menú contextual o paleta). Conserva permisos, fechas y symlinks. El zip se escribe en un temporal y lo extraído en una carpeta temporal, y se publican enteros con otro nombre si el suyo está ocupado. Si el zip tiene una sola carpeta raíz se extrae tal cual. Rechaza entradas que salen del destino (`../`), quita setuid/setgid y crea los symlinks al final. Zips cifrados no.
  - duplicar (`Ctrl+Shift+D`): copia la selección en la misma carpeta, como `x (copia).txt`.
- **Portapapeles del sistema**: al copiar deja las rutas como texto. Al pegar acepta rutas y URI `file://`, entradas de Nautilus/GNOME en Linux y archivos copiados desde Finder en macOS.
- **Deshacer (Ctrl+Z)** y **rehacer** (`Ctrl+Shift+Z` / `Ctrl+Y`), con una pila de 50 pasos. Rehacer cubre copiar, mover, renombrar y papelera; cualquier acción nueva vacía la pila de rehacer. Comprueba la identidad y los metadatos del árbol afectado antes de revertir copiar, mover, renombrar y crear carpetas:
  - papelera → restaura desde la papelera.
  - mover/cortar → lo devuelve a su sitio.
  - renombrar → recupera el nombre anterior.
  - copiar → manda las copias a la papelera (no las borra).
  - nueva carpeta → la quita si sigue como quedó al crearla o nombrarla. Crear y nombrar cuentan como un solo paso.
  - nuevo archivo → lo quita si sigue vacío y sin cambios. Crear y nombrar también son un solo paso.
  - duplicar → como copiar.
  - Nunca sobrescribe: si el sitio original está ocupado, avisa y no hace nada. El borrado permanente no se puede deshacer.
- Entrada de rutas con `Ctrl+L` / `⌘L`, con soporte de rutas absolutas, relativas, `~` y `~/`.
- Ordenación por nombre, tamaño o fecha al pulsar las cabeceras. Conserva las carpetas primero y la selección actual.
- Selección múltiple (Ctrl/Shift + clic, Shift + flechas, Ctrl+A) y menú contextual.
- Iconos SVG propios en `assets/icons/`, embebidos en el binario con `include_bytes!` y teñidos con el color del tema.

Atajos en Linux:

| Tecla | Acción |
|---|---|
| `↑` `↓` / `j` `k` | mover |
| `PgUp` `PgDn` `Home`/`g` `End` | saltar |
| `⏎` `→` `l` / doble click | abrir |
| `⌫` `←` `h` | subir |
| `.` | mostrar/ocultar ocultos |
| `t` | tema: Auto → Claro → Oscuro |
| `i` | idioma: ES → CA → EN |
| `Alt+↑` | subir |
| `Ctrl+C` `Ctrl+X` `Ctrl+V` | copiar / cortar / pegar |
| `Ctrl+Z` | deshacer (hasta 50 pasos) |
| `Ctrl+Shift+Z` / `Ctrl+Y` | rehacer |
| `Ctrl+Shift+F` | buscar en subcarpetas |
| `Ctrl+A` · `Shift+↑↓` · Ctrl/Shift+clic | seleccionar |
| `F2` | renombrar (`⏎` confirma, `Esc` cancela) |
| `Supr` | mover a la papelera |
| `Shift+Supr` | eliminar permanentemente (pide confirmación) |
| `Ctrl+Shift+N` | nueva carpeta |
| `F5` / `Ctrl+R` | actualizar |
| `Ctrl+H` / `.` | ocultos |
| `Ctrl+D` | fijar o desfijar la carpeta actual |
| `Ctrl+L` | escribir una ruta (`Enter` abre, `Esc` cancela) |
| `Alt+←` `Alt+→` · botones laterales del ratón | atrás / adelante |
| `Ctrl+F` / `/` | buscar en la carpeta |
| `Ctrl+Alt+N` | nuevo archivo |
| `Ctrl+Shift+D` | duplicar |
| `Ctrl+Alt+C` | copiar ruta |
| `Ctrl+I` / `Alt+⏎` | propiedades |
| `F4` | abrir terminal aquí |
| `Ctrl+T` · `Ctrl+W` · `Ctrl+Tab` | pestaña nueva · cerrar pestaña · siguiente |
| `Ctrl+N` | nueva ventana |
| `F3` · `Tab` | dos paneles · cambiar de panel |
| `Mayús+F5` · `Mayús+F6` | copiar · mover al otro panel |
| `Espacio` | vista previa |
| `Ctrl+1` · `Ctrl+2` | vista de lista · vista de iconos |
| `F2` con varios seleccionados | renombrar varios |
| clic derecho | menú contextual |
| `Esc` | cerrar menú / quitar selección |
| `Ctrl+K` / `Ctrl+Shift+P` | paleta de comandos |
| `q` / `Ctrl+Q` | salir |

En macOS usa `⌘` en los atajos con `Ctrl` y para alternar la selección con clic. Los archivos ocultos se alternan con `⇧⌘.`. Para mover a la papelera usa `⌘⌫`, y para el borrado permanente `⇧⌘⌫`.

## Amazon S3

### Conexiones

La sección **Amazon S3** de la barra lateral lista las conexiones guardadas. `+` añade una y el lápiz la edita. Cada conexión elige sus credenciales:

- **del sistema**: la cadena estándar de AWS (variables de entorno, `~/.aws/credentials`, SSO…), con un perfil opcional. Es la conexión `AWS` que existe por defecto.
- **claves propias**: access key, secret key y, si hace falta, session token.

Y, como opciones de cualquier conexión:

- **host (endpoint)**: un servidor compatible con S3 (el emulador oficial de AWS, MinIO, R2…). Vacío = AWS.
- **región**: si no se indica, la del perfil o `us-east-1`.
- **rutas path-style** (`host/bucket/clave`): necesarias en casi todos los servidores compatibles y cuando el host es una IP.
- **certificado CA**: un PEM adicional en el que confiar, para servidores con certificado propio.

Se guardan en `~/.config/fex/s3` (Linux) o `~/Library/Application Support/fex/s3` (macOS), con permisos `0600`. La **clave secreta** y el token de sesión van al llavero del sistema (entrada `fex-s3://<nombre>`); en el fichero solo queda el ID de la clave de acceso. Los ficheros de versiones anteriores que aún tienen `secret_key` se pasan al llavero la primera vez que fex los carga. Si no hay llavero, el secreto se queda en el fichero, como antes, y fex lo avisa. También se puede editar a mano; una línea `secret_key` escrita a mano se pasa al llavero igual:

```text
[AWS]
profile = default

[Emulador]
endpoint = https://127.0.0.1:9297
region = us-east-1
access_key = AKIA…
path_style = true
ca_file = ~/ruta/al/ca.pem
```

### Operaciones

Dentro de un bucket funcionan las mismas acciones que en local:

- **copiar, cortar y pegar** entre local y S3 en cualquier sentido, y entre buckets del mismo perfil (copia servidor a servidor, sin pasar por tu máquina). Las carpetas se copian enteras.
- **renombrar, nueva carpeta y borrar.** S3 no tiene papelera: `Supr` pide confirmación y borra de forma permanente.
- **descargar** (`Ctrl+D` / `⌘D`) ficheros o carpetas a una carpeta local elegida.
- **deshacer** copias, movimientos dentro de S3, renombrados y carpetas nuevas. Mover entre local y S3 no se puede deshacer.
- **cancelar** desde el pie de la ventana, como en local.

Garantías, iguales que en local:

- **Nunca sobrescribe.** Las escrituras usan `If-None-Match: *`: si el destino ya existe, S3 las rechaza y fex elige otro nombre ("x (2).txt").
- **Nunca borra ni mueve algo que haya cambiado.** Los borrados y las copias de origen usan el ETag leído (`If-Match`). Si otro proceso modificó el objeto entretanto, la operación se detiene y lo avisa.
- **Sin carpetas a medias.** Si falla a mitad de una carpeta, se borra lo que ya se había copiado de ella. Las descargas se montan en un temporal y se publican enteras.
- Los ficheros grandes se suben por partes (subida multiparte) y las copias de más de 5 GB también.

Permisos IAM necesarios: `s3:ListBucket`, `s3:GetObject`, `s3:PutObject`, `s3:DeleteObject` y `s3:AbortMultipartUpload`. Los servicios compatibles con S3 (MinIO, R2…) deben admitir escrituras condicionales (`If-None-Match`); si no, las escrituras fallan en vez de sobrescribir.

## Servidores SFTP y FTP

La sección **Servidores** de la barra lateral lista tus servidores: los que añadas con `+` y los `Host` de `~/.ssh/config` (sin comodines), que aparecen solos. Dentro funcionan las mismas acciones que en local y S3: copiar, cortar y pegar en cualquier sentido (también entre dos servidores), renombrar, nueva carpeta, borrar (permanente, con confirmación: no hay papelera), descargar, deshacer, progreso y cancelar. Un doble clic en un fichero lo baja a la caché y lo abre con la aplicación del sistema; es una copia, y los cambios no vuelven al servidor.

**SFTP** (`russh`, Rust puro):

- Acceso, por orden: ssh-agent, la clave de la conexión o las de `~/.ssh` (`id_ed25519`, `id_ecdsa`, `id_rsa`) y, si hace falta, contraseña. Una clave cifrada pide su frase.
- La huella del servidor se comprueba contra `~/.ssh/known_hosts`. Si el servidor es nuevo, se muestra su huella SHA256 y solo se apunta si la aceptas. Si la clave cambió, se rechaza la conexión sin preguntar.

**FTP** (`suppaftp`):

- Primero FTPS (TLS explícito), verificando el certificado con los del sistema o con un certificado CA propio (`ca_file`, para NAS con certificado propio).
- Si el servidor no admite TLS, pregunta antes de conectar sin cifrar, y lo recuerda para esa conexión.
- Admite acceso anónimo.

**Contraseñas** en el llavero del sistema (Secret Service/GNOME Keyring o KWallet en Linux, Llavero en macOS), nunca en ficheros:

- Cada una se guarda como `sftp://usuario@host:puerto` o `ftp://…`. Se ven y se borran con Seahorse, KWalletManager o Acceso a Llaveros.
- **Recordar en el llavero** viene marcado en el diálogo de contraseña y en el formulario. Si lo desmarcas, la contraseña solo vale para esta sesión y se borra la que hubiera guardada.
- Si cambias el host, el usuario o el puerto de un servidor, la contraseña guardada se mueve a la entrada nueva; la vieja se borra solo cuando la nueva está guardada.
- Si no hay llavero, se pide cada vez.

**Garantías:** nunca sobrescribe. SFTP crea los ficheros con `O_EXCL` y su `rename` no pisa. FTP no tiene creación exclusiva: se comprueba que el nombre está libre justo antes, y queda una ventana mínima si otro cliente escribe ese mismo nombre a la vez. Lo subido se escribe con un nombre temporal oculto (`.fex-upload-…`) y se publica al final, y lo descargado se monta en una carpeta temporal. Deshacer solo borra lo creado si sigue igual (tipo, tamaño y fecha).

Las conexiones se guardan en `~/.config/fex/servers` (`~/Library/Application Support/fex/servers` en macOS), sin contraseñas:

```text
[nas]
protocol = sftp
host = nas.local
user = ana
auth = key            # auto (agente y claves de ~/.ssh), key o password
key = ~/.ssh/id_nas
path = /volume1/fotos

[web]
protocol = ftp
host = ftp.example.com
user = ana
auth = password       # o anonymous
plain_ftp = true      # permitir FTP sin cifrar si el servidor no admite FTPS
ca_file = ~/nas.pem   # FTPS con certificado propio
```

## Atajos personalizados

Los atajos se cambian en un fichero de texto: `~/.config/fex/keymap` en Linux (respeta `XDG_CONFIG_HOME`) y `~/Library/Application Support/fex/keymap` en macOS. Lo más cómodo es abrirlo desde la paleta con **Editar atajos de teclado**: la primera vez se crea con todos los comandos comentados. También se puede ver la plantilla con `fex --list-commands`.

```text
# comando = atajo, atajo     (`mod` es Ctrl en Linux y ⌘ en macOS)
file.new_folder = mod-n
view.hidden     = linux:mod-h, mac:mod-shift-.
app.quit        =            # sin atajo
```

Tus atajos sustituyen los del comando y ganan si chocan con los de otro. Las líneas con errores se ignoran y se avisa en la barra de estado. Tras guardar, usa **Recargar atajos de teclado** en la paleta.

## Extender fex

Cada acción es un comando declarado una vez en `src/app/commands.rs`: de ahí salen el atajo, el menú contextual, la barra de herramientas y la paleta. Cada backend declara sus capacidades en `src/backend.rs`, y lo que no soporta desaparece solo de la interfaz. Los detalles están en [ARCHITECTURE.md](ARCHITECTURE.md).

## Requisitos

- Rust 1.98.1.
- Linux (Debian/Ubuntu):

  ```sh
  sudo apt install libxkbcommon-dev libxkbcommon-x11-dev libxcb1-dev libwayland-dev libvulkan-dev \
    libfontconfig-dev libzstd-dev pkg-config clang cmake
  ```

- En Linux, un driver Vulkan funcional (`vulkaninfo --summary`).
- En macOS, Xcode seleccionado y el compilador de Metal disponible mediante `xcrun -f metal`.

## Compilar

```sh
cargo build --release
```

En un Mac con Apple Silicon puedes compilar y arrancar el binario arm64 con:

```sh
cargo build --release --locked --target aarch64-apple-darwin
./target/aarch64-apple-darwin/release/fex ~
```

## Instalar la beta

Desde el repositorio, ejecuta `make install` para compilar e instalar Fex en `~/.local/bin/fex`. El instalador detecta Linux o macOS con Apple Silicon y compila en modo release para la CPU de la máquina (`target-cpu=native`, ThinLTO y una unidad de generación de código). En macOS necesitas un toolchain de Rust arm64. El binario puede requerir instrucciones que no estén disponibles en otros procesadores. Puedes cambiar el destino con `make install BINDIR=/ruta/al/bin`.

El workflow de cada plataforma genera un paquete descargable como artefacto de la ejecución. También puedes generarlo con:

```sh
./scripts/package.sh
```

- Linux genera `dist/fex-linux-x86_64.tar.gz` (o la arquitectura de la máquina). Extrae el archivo y ejecuta `./fex/install.sh`. Instala el binario en `~/.local/bin` y el acceso del lanzador en el directorio de aplicaciones del usuario. El instalador necesita Python 3.
- macOS genera `dist/Fex-macos-arm64.zip`. Extrae `Fex.app` y cópiala a Aplicaciones. El paquete de esta beta se genera sin firma Developer ID ni notarización.

## Validación de la beta

La suite incluye pruebas de copias concurrentes, destinos ocupados y enlaces rotos, errores en copias recursivas, nombres no UTF-8, atributos extendidos, reintentos y deshacer sobre archivos modificados.

Para validar el uso diario en una máquina real, comprueba navegación y ordenación durante los refrescos, portapapeles con el explorador del sistema, papelera y deshacer, y copia de una carpeta a un disco externo. Comprueba también un fallo de espacio o desconexión y revisa las rutas que muestra el resumen antes de reintentar.

Las comprobaciones de metadatos detectan cambios entre pasos de una operación. La validación pendiente incluye modificaciones externas durante la eliminación recursiva, pérdida de alimentación y sistemas de archivos de red. Un cierre forzado puede dejar un directorio temporal oculto `.fex-copy-*` en el destino. Las copias de enlaces simbólicos conservan el enlace, mientras que sus atributos extendidos siguen pendientes.

## Telemetría local

fex apunta eventos en un fichero JSONL para depurar el uso diario. **No se envía nada a la red**: el fichero solo sale de la máquina si lo compartes tú.

- Linux: `~/.local/state/fex/telemetry.jsonl` (o `$XDG_STATE_HOME/fex/`). macOS: `~/Library/Logs/fex/telemetry.jsonl`. `fex --telemetry-path` imprime la ruta.
- Una línea por evento con `ts` (ms Unix), `pid` y `ev`:
  - `session_start` y `session_end`: versión, sistema, Wayland o X11, escritorio.
  - `startup`: tiempos hasta la app lista, la ventana y el primer frame.
  - `command`: id del comando y lo que tardó en el hilo de UI. Los movimientos de cursor solo si pasan de 16 ms.
  - `list` y `list_error`: backend, número de entradas y duración. Los refrescos solo si pasan de 100 ms o fallan.
  - `job_start` y `job_end`: tipo de operación, elementos, bytes, duración, MB/s, cancelación y tipo de cada error.
  - `error_notice`: cada error que ve el usuario, con el último comando.
  - `ui_stall`: el hilo de UI estuvo bloqueado más de 150 ms, con el último comando.
  - `panic`: mensaje, fichero y línea, hilo y último comando.
- La carpeta personal se escribe como `~`, pero los nombres de archivos y carpetas que salgan en los errores sí aparecen. Revísalo antes de compartirlo.
- Pasados 8 MiB pasa a `telemetry.old.jsonl`, así que ocupa como mucho 16 MiB.
- Se desactiva con `telemetry = false` en `prefs` o con `FEX_TELEMETRY=0` (la variable manda).

## Medir en Linux

```sh
# Tiempos internos (desde main): app lista, ventana creada, primer frame
./target/release/fex ~

# Arranque real en frío, incluyendo exec + carga de .so + teardown
hyperfine --warmup 3 './target/release/fex --exit-after-first-frame ~'

# Solo I/O, sin GUI (para comparar tamaños de directorio y FS)
./target/release/fex --bench /usr/lib
```

`--exit-after-first-frame` (o `FEX_EXIT_AFTER_FIRST_FRAME=1`) cierra la app tras el primer frame, así que hyperfine mide el arranque completo.

Lo que debes mirar:

- **`app lista`** incluye la inicialización de la plataforma (conexión Wayland y fuentes). Si pasa de ~40 ms, sospecha de fontconfig. La primera vez que se construye su caché es lenta.
- **`ventana creada` → `primer frame`** es sobre todo la creación del device wgpu/Vulkan y la compilación de shaders. Es el sospechoso nº 1 si no bajas de 200 ms.
- El tiempo del listado aparece en la barra inferior. No debería influir en el primer frame.

Más herramientas:

```sh
# Coste de cada frame (dibujar + presentar), por stderr: haz scroll y ciérrala
ZED_MEASUREMENTS=1 ./target/release/fex DIR 2> frames.log

# OpenGL en vez de Vulkan (oculta el driver Vulkan)
VK_DRIVER_FILES=/nonexistent.json ./target/release/fex DIR

# Sin GPU: OpenGL por software (llvmpipe)
VK_DRIVER_FILES=/nonexistent.json LIBGL_ALWAYS_SOFTWARE=1 GALLIUM_DRIVER=llvmpipe ./target/release/fex DIR
```

### Resultados de referencia

Medido el 2026-11-30 en Linux (Wayland, CachyOS) con una iGPU AMD Renoir (Radeon Vega, RADV, Mesa 26.3) y 16 hilos de CPU, binario release. La carpeta de 100.000 ficheros estaba en tmpfs: en disco y con la caché fría, listar tarda más.

Arranque (`--exit-after-first-frame`, 5–10 ejecuciones):

| Modo | App lista | Primer frame | exec → salida |
|---|---|---|---|
| iGPU Vulkan | ~18 ms | ~118 ms | ~150 ms |
| iGPU Vulkan, sin caché de shaders | ~18 ms | ~160 ms | ~190 ms |
| iGPU OpenGL | ~18 ms | ~88 ms | ~132 ms |
| CPU (llvmpipe) | ~18 ms | ~90 ms | ~167 ms (2,6× más CPU) |

Con 100.000 ficheros el primer frame no cambia (~122 ms): la ventana pinta antes de que llegue el listado.

Listado (`--bench`): 4.171 entradas en 5,5 ms (+5 ms de `stat`); 100.000 en 32–43 ms (+130 ms de `stat`, en segundo plano).

Memoria con la ventana abierta, en reposo:

| Modo | Carpeta | RSS | PSS | Anónima |
|---|---|---|---|---|
| iGPU Vulkan | home (15) | 91 MB | 49 MB | 19 MB |
| iGPU Vulkan | 100.000 ficheros | 111 MB | 69 MB | 38 MB |
| iGPU OpenGL | 100.000 ficheros | 125 MB | 73 MB | 46 MB |
| CPU (llvmpipe) | 100.000 ficheros | 189 MB | 140 MB | 89 MB |

Cada entrada cuesta unos 200 B. En reposo la CPU está a cero (sin sondeos ni repintados).

Scroll en la carpeta de 100.000 (`ZED_MEASUREMENTS`, rueda, barra, `PgDn`, `Home`/`End`):

| Modo | Frames | Mediana | p95 | p99 | > 16,7 ms |
|---|---|---|---|---|---|
| iGPU Vulkan | 1.099 | 5,3 ms | 6,1 ms | 6,4 ms | 0 |
| iGPU OpenGL | 1.226 | 6,1 ms | 6,6 ms | 7,0 ms | 0 |
| CPU (llvmpipe) | 283 | 13,3 ms | 21,8 ms | 25,1 ms | 29 % |

Vulkan sigue por defecto: OpenGL arranca ~30 ms antes, pero pinta cada frame más despacio y usa más memoria. Sin GPU, fex funciona, pero el scroll no es fluido.

## Siguiente paso si no llega a 200 ms

1. Comprueba la caché de pipelines de Vulkan del driver (Mesa la guarda en `~/.cache/mesa_shader_cache`). Mide en frío borrándola y en caliente sin borrarla.
2. Prueba `WGPU_BACKEND=gl` para comparar con el backend Vulkan.
3. Si sigue lento, usa el modo daemon: un proceso residente que abre ventanas bajo demanda.

## Tests

```sh
cargo test --release
```

Los tests unitarios cubren las operaciones de ficheros, el deshacer, los formatos de portapapeles, la edición de texto UTF-8, i18n, la detección de discos y la persistencia de carpetas fijadas. Las escrituras en S3 se prueban contra un S3 falso en memoria (`src/s3/fake.rs`).

### SFTP y FTP contra servidores reales

Hay dos tests de integración que no corren por defecto. El de SFTP necesita un `sshd` en `127.0.0.1:2222` que acepte las claves `client_ed25519` y `client_enc` (frase `frase-secreta`) de un directorio, con la subcarpeta `data/` escribible. El de FTP necesita FTPS en `127.0.0.1:2121` con un certificado firmado por `ca.pem`, FTP sin cifrar en `:2122`, el usuario `fex`/`clave-ftp` y anónimo, con raíz en `data/` (por ejemplo, con `pyftpdlib`).

```sh
FEX_SFTP_TEST=/ruta/sshd FEX_FTP_TEST=/ruta/ftpd cargo test -- --ignored --test-threads=1 sftp_real ftp_real
```

### S3 contra el emulador oficial de AWS

Hay un test de integración contra el [emulador oficial de AWS](https://docs.aws.amazon.com/emulator/latest/userguide/getting-started-linux.html) (`aws-emulator`). No corre por defecto. Comprueba de punta a punta:

- TLS con la CA del emulador y path-style;
- claves propias y credenciales del sistema;
- subida multiparte de 20 MiB y que nunca se sobrescribe (`If-None-Match`);
- copiar, mover, renombrar, deshacer y descargar carpetas;
- borrados condicionales (`If-Match`).

```sh
# Instalar (Debian/Ubuntu; hay RPM y arm64 en la guía) y arrancar sin telemetría
curl -fsSLo aws-emulator.deb https://downloads.aws.com/aws-emulator/packages/aws-emulator/LTS/latest/aws-emulator_amd64.deb
sudo apt-get install -y ./aws-emulator.deb
EMULATOR_TELEMETRY=off aws-emulator &

cargo test -- --ignored emulador
```

Lee el endpoint, las claves y la CA de `~/.aws/emulator/9297/` (otro directorio con `FEX_S3_EMULATOR_DIR`). Para usar el emulador desde fex, crea una conexión con esos mismos datos: host `https://127.0.0.1:9297`, región `us-east-1`, las claves de `emulator_credentials`, path-style activado y el certificado `ca.pem`.

## Límites del POC

No incluye todavía:

- iconos por MIME (ahora por extensión); miniaturas solo de imágenes
- rehacer de carpetas y archivos nuevos, de pegar reemplazando y de S3
- reanudar transferencias cortadas
- un fichero de activación de `org.freedesktop.FileManager1` (el servicio solo funciona con fex abierto)
- copiar entre conexiones S3 distintas, y entre S3 y un servidor SFTP/FTP
- editar ficheros remotos en sitio (se abre una copia local) y miniaturas o búsqueda dentro de servidores
- certificados de servidor SSH (solo claves de host) y `ProxyJump`/`Match` de `~/.ssh/config`
- búsqueda por contenido
- probarlo con lector de pantalla: listas, pestañas, diálogos, botones y campos exponen rol, nombre y selección por AccessKit (AT-SPI / AX de macOS), pero nadie lo ha probado aún con Orca ni VoiceOver

Ver [SECURITY.md](SECURITY.md) (en inglés) para el modelo de amenazas y lo pendiente.

## Licencia

MIT. Ver [LICENSE](LICENSE).
