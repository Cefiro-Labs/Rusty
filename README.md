# Rusty

Terminal nativa para macOS escrita en Rust (gpui + alacritty_terminal + russh), con perfiles
Local, SSH, Telnet, Serie, RDP y VNC, grupos y SFTP.

## Instalar

```bash
scripts/bundle.sh
```

Crea `dist/Rusty.app` (con icono). Arrástrala a Aplicaciones. Para desarrollo:
`cargo run --release`.

## Atajos

| Atajo | Acción |
|---|---|
| ⌘T | Nueva pestaña local (en la carpeta de la actual) |
| ⌘N | Nueva ventana |
| ⌘W | Cerrar panel / pestaña |
| ⌘D / ⇧⌘D | Dividir a la derecha / abajo |
| ⌘[ / ⌘] | Panel anterior / siguiente |
| ⇧⌘[ / ⇧⌘], ⌃Tab | Pestaña anterior / siguiente |
| ⌘1…⌘9 | Ir a la pestaña N (⌘9 = última) |
| ⌘P | Buscar host / conectar a `user@host[:puerto]` |
| ⌘B | Mostrar / ocultar barra lateral |
| ⇧⌘F | Panel SFTP de la pestaña SSH activa |
| ⌘F | Buscar en el terminal (↑/Intro = más antiguo, ↓ = más reciente, Esc cierra) |
| ⌘, | Ajustes |
| ⌘C / ⌘V / ⌘A / ⌘K | Copiar / pegar / seleccionar todo / limpiar |
| ⌘ + clic | Abrir enlace (URLs y enlaces OSC 8) |
| ⇧ + ratón | Seleccionar aunque la app capture el ratón (vim, htop) |
| ⌥ + arrastrar | Selección en bloque |

## Pestañas, paneles y ventanas

- Arrastra una pestaña para reordenarla; doble clic para renombrarla; **×** para cerrarla.
- Clic derecho en una pestaña: renombrar, color, duplicar, mover a otra ventana o a una
  nueva, cerrar las demás / las de la derecha.
- Arrastra el separador entre paneles para cambiar su tamaño.
- Clic derecho en el terminal: copiar, pegar, buscar, dividir, SFTP, limpiar, cerrar
  (o pegar directamente, según Ajustes).
- Al reabrir Rusty vuelven las ventanas, pestañas y divisiones (los shells locales en su
  carpeta; las SSH se reconectan). Se desactiva en Ajustes.
- Si una conexión SSH se cae, la pestaña no se cierra: **R** o **Intro** reconecta.

## Ajustes (⌘,)

Tema (Catppuccin Mocha/Latte, Dracula, Nord, Gruvbox, Solarized, One Dark, Tokyo Night),
fuente, tamaño, interlineado, cursor, opacidad con desenfoque, copiar al seleccionar,
clic derecho, reabrir sesión e historial. Se aplican al momento y se guardan en
`~/.config/rusty/settings.toml`.

## Perfiles y grupos

La barra lateral muestra tus perfiles agrupados y, aparte, los `Host` de `~/.ssh/config`.

- **+ Perfil** / **+ Grupo** abajo; al pasar el ratón por un grupo: **+** (perfil en ese
  grupo), **✎** renombrar, **✕** borrar (sus perfiles pasan a «Sin grupo»).
- **✎** en un perfil abre el editor: tipo, nombre, grupo, color, y los campos del tipo.
  Desde ahí también se puede **Duplicar** o **Borrar**.
- **+** en un host de `~/.ssh/config` lo copia como perfil editable.
- Clic en un perfil abre una pestaña. ⌘P busca entre todos.

| Tipo | Campos |
|---|---|
| Local | shell, argumentos, carpeta inicial, variables de entorno |
| SSH | host (o alias de `~/.ssh/config`), puerto, usuario, autenticación, clave, ProxyJump, guardar contraseña |
| Telnet | host, puerto |
| Serie | dispositivo (`/dev/cu.*`, detectados automáticamente), baudios (8N1) |

Se guardan en `~/.config/rusty/profiles.toml`; los hosts del antiguo `config.toml` se
importan la primera vez.

### SSH

Autenticación «Automático»: ssh-agent → claves (pide frase de paso) → keyboard-interactive →
contraseña. También se puede fijar a un solo método. Con «Guardar la contraseña en el
Llavero» la contraseña se guarda en el Llavero de macOS (servicio «Rusty») tras el primer
acceso correcto, y se borra sola si deja de funcionar. Las huellas de host se verifican
contra `~/.ssh/known_hosts`.

- **Certificados de host**: si `known_hosts` tiene una línea `@cert-authority` que cubre el
  host, Rusty pide el certificado y lo acepta sin preguntar cuando lo firma esa CA, está en
  vigor y es para ese nombre. Si no, vuelve a la clave normal (y pregunta como siempre).
- **Redirecciones de puertos** en el perfil o en vivo (clic derecho en el terminal →
  «Redirecciones de puertos…»):
  - Local `8080:db.interna:5432` (como `ssh -L`)
  - Remota `9000:localhost:3000` (como `ssh -R`)
  - SOCKS `1080` (como `ssh -D`; SOCKS4/4a/5)

  Se rearrancan al reconectar. También se leen `LocalForward`, `RemoteForward` y
  `DynamicForward` de `~/.ssh/config`.
- **Reenviar el agente** (`ForwardAgent`) y **X11** (`ForwardX11`; necesita XQuartz).
- **Proxy**: SOCKS5 o HTTP CONNECT (`[usuario:clave@]host:puerto`) o un comando
  (`ProxyCommand`, con `%h %p %r`), también desde `~/.ssh/config`.

### Script de inicio de sesión

En cualquier perfil: pares «espera → escribe». Rusty mira la salida (sin colores) y cuando
aparece el texto (o `/regex/` si va entre barras; vacío = en cuanto empiece) escribe la
respuesta y pulsa Intro. Admite `\n \t \e`. Sirve para menús, `sudo -i`, `cd`, etc.
Se guarda en texto plano en `profiles.toml`: para contraseñas mejor el Llavero.

### Escritorio remoto: RDP y VNC

Perfiles de tipo **RDP** (Windows; IronRDP) y **VNC** (vnc-rs). El panel muestra primero la
consola de conexión (contraseña, huella del servidor) y, al conectar, se convierte en el
escritorio remoto, ajustado al panel. Las pestañas, divisiones y la restauración de sesión
funcionan igual que con un terminal.

- **RDP**: TLS + NLA (CredSSP/NTLM). El escritorio pide el tamaño del panel en píxeles
  reales y escala de Windows acorde (nítido en Retina). La primera vez muestra la huella
  SHA-256 de la clave del servidor y la recuerda en `~/.config/rusty/rdp_known_hosts`.
- **VNC**: contraseña VNC, o usuario y contraseña de macOS para la «Compartición de pantalla»
  de otro Mac (autenticación ARD). Codificaciones Tight (JPEG), ZRLE, TRLE, CopyRect y Raw.
  El portapapeles remoto se copia al del Mac.
- Teclado: el texto (con tildes, ñ y teclas muertas) va como texto; las teclas especiales y
  ⌃+tecla como teclas. ⌘V pega el portapapeles en el remoto; el resto de atajos con ⌘ siguen
  siendo de Rusty.
- La contraseña se puede guardar en el Llavero.

### Zmodem

Si en el servidor ejecutas `sz archivo`, Rusty lo recibe en Descargas; con `rz`, te pide los
archivos y los envía. El progreso sale en el propio terminal; ⌃C cancela.

## SFTP

⇧⌘F o el botón «SFTP». El panel sigue a la pestaña activa y reutiliza su conexión SSH ya
autenticada (también tras reconectar); si la pestaña aún está conectando, espera.

- Abre en la carpeta del terminal si se conoce; **⌖** vuelve a ella, **⌂** a la de inicio.
  La ruta se puede escribir. **.\*** muestra ocultos.
- Doble clic descarga a Descargas. Clic derecho o **⋯**: editar en local, descargar
  (también carpetas), renombrar/mover, permisos, copiar ruta, borrar (carpetas incluidas).
- **Editar en local** abre el archivo con tu editor y lo sube cada vez que guardas.
- **↑ Archivos**, **↑ Carpeta** o arrastrar desde Finder (archivos y carpetas); **+ Carpeta**.

Para que Rusty sepa la carpeta del shell remoto, el título debe ser «user@host: ruta»
(lo normal en Debian/Ubuntu) o el shell debe enviar OSC 7. En bash, por ejemplo:

```bash
PROMPT_COMMAND='printf "\033]7;file://%s%s\007" "$HOSTNAME" "$PWD"'
```

## Tests

```bash
cargo test
```

Incluye un test de extremo a extremo con un servidor SSH/SFTP en localhost, Telnet contra
un servidor local y Serie contra un pseudoterminal. Tests opcionales contra un OpenSSH real:

```bash
RUSTY_SSHD_PORT=2222 RUSTY_SSHD_KEY=~/.ssh/clave_de_prueba RUSTY_SSHD_CA=ca.pub cargo test real_openssh -- --ignored
```

(`RUSTY_SSHD_CA` es la CA que firmó el `HostCertificate` del servidor.) Y contra `rz`/`sz`
reales (`cargo install rzsz`):

```bash
RUSTY_RZSZ_BIN=~/.cargo/bin cargo test with_rzsz -- --ignored
```

VNC se prueba siempre contra `rustvncserver`. RDP, contra el servidor de IronRDP compilado
aparte (con NLA y un certificado autofirmado):

```bash
RUSTY_RDP_SERVER="ruta/al/servidor cert.pem key.pem" cargo test against_ironrdp_server -- --ignored
```
