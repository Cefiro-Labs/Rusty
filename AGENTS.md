# AGENTS.md

Guía para agentes de IA (Claude Code, Codex, etc.) que trabajan en este repositorio.

## Qué es

Rusty es un terminal nativo **solo para macOS** escrito en Rust: pestañas, divisiones y
ventanas con perfiles Local, SSH (con SFTP, redirecciones, ProxyJump, X11, agente), Telnet,
Serie, RDP y VNC. La UI usa `gpui` (Metal), la emulación de terminal `libghostty-vt`
y SSH `russh`/`russh-sftp`. El README (en español) describe todas las funciones de cara al
usuario; consúltalo antes de cambiar un comportamiento visible.

## Comandos

```bash
cargo run --release          # ejecutar en desarrollo
cargo build --release        # compilar
cargo test                   # todos los tests (incluye e2e SSH/SFTP, Telnet, Serie y VNC en localhost)
cargo test <nombre>          # un test concreto
cargo fmt                    # formato (rustfmt.toml: max_width = 120)
cargo clippy --release       # lint
scripts/bundle.sh            # crea dist/Rusty.app firmada ad hoc
```

Tests opcionales (`#[ignore]`), contra servidores reales:

```bash
RUSTY_SSHD_PORT=2222 RUSTY_SSHD_KEY=~/.ssh/clave RUSTY_SSHD_CA=ca.pub cargo test real_openssh -- --ignored
RUSTY_RZSZ_BIN=~/.cargo/bin cargo test with_rzsz -- --ignored
RUSTY_RDP_SERVER="ruta/al/servidor cert.pem key.pem" cargo test against_ironrdp_server -- --ignored
```

Solo compila y se ejecuta en macOS (Metal, Llavero, `security-framework`, rutas como
`/System/Library/Fonts`). En Linux no se puede compilar ni probar la app.

## Arquitectura

Un único crate binario (`src/main.rs` declara todos los módulos). Edition 2024.

### Flujo general

1. `main.rs` carga ajustes, registra atajos y menús, y abre las ventanas (restaurando la
   sesión guardada).
2. `workspace.rs` es el contenido de una ventana: barra de pestañas, árbol de paneles
   divididos, barra lateral, panel SFTP y modales. También guarda/restaura la sesión.
3. Cada panel es un `TerminalView` (o una vista de escritorio remoto) que dibuja un
   `Session`.
4. `session.rs` define `Session`: una instancia de `vt::Terminal` (`libghostty-vt`) alimentada por un flujo de
   bytes de algún backend. Hilos lector/escritor comunican con la UI mediante canales
   `flume` (`SessionEvent` hacia la UI, `BackendMsg` hacia el backend). El estado de
   conexión es un `Link` (`AtomicU8`: `LINK_CONNECTING`, `LINK_UP`, `LINK_DOWN`).
5. Cada backend expone `connect_session(...) -> Session`: `ssh.rs`, `telnet.rs`,
   `serial.rs`, `rdp_client.rs`, `vnc_client.rs`; el shell local (PTY con
   `portable-pty`) está en `session.rs`.
6. El código async (SSH, RDP) corre en un runtime tokio global: `ssh::runtime()`. El resto
   usa hilos `std::thread`.

### Módulos

| Módulo | Qué hace |
|---|---|
| `main.rs` | Arranque, menús de la app, fuentes del sistema |
| `workspace.rs` | Ventana: pestañas, divisiones, paneles, modales, guardar/restaurar sesión |
| `terminal_view.rs` | Dibuja un `Session`; teclado, ratón, scroll, búsqueda, enlaces |
| `vt/` | Wrapper Rust seguro sobre `libghostty-vt` (C ABI 1.0, enlace estático vía `build.rs`): terminal, `RenderState`, búsqueda, selección, encoders de teclado/ratón y Kitty Graphics |
| `session.rs` | `Session`, PTY local, eventos, reconexión, integración Zmodem/scripts/log |
| `shell_integration.rs` | Integración automática de shell local (`zsh`, `bash`, `fish`) con OSC 7 y OSC 133 |
| `secure_input.rs` | Entrada segura de macOS (`EnableSecureEventInput`/`DisableSecureEventInput`) balanceada |
| `keys.rs` | Pulsaciones gpui → bytes de terminal (xterm, Option como Meta) |
| `ssh.rs` | Cliente russh: autenticación, known_hosts, certificados, ProxyJump, runtime tokio |
| `ssh_config.rs` | Lector mínimo de `~/.ssh/config` (Host, comodines, Include) |
| `forward.rs` / `forwards_dialog.rs` | Redirecciones -L/-R/-D y su diálogo en vivo |
| `proxy.rs` | SOCKS5, HTTP CONNECT y ProxyCommand |
| `gateway.rs` / `gateway_dialog.rs` | Gateways (proxy, salto SSH o VPN en la micro-VM) por los que salen perfiles y carpetas; `connect()` da el flujo a cada backend; known_hosts por gateway |
| `vmd.rs` | Gateways VPN: arranca el daemon `rusty --vmd` (crate `vm/vmm`), levanta el túnel con la configuración del Llavero y abre flujos dentro; estados para la barra lateral |
| `x11.rs` | Reenvío X11 hacia XQuartz |
| `sftp_panel.rs` | Panel SFTP lateral que reutiliza la conexión SSH de la pestaña |
| `telnet.rs` | Cliente Telnet (ECHO, SGA, NAWS, TERMINAL-TYPE) |
| `serial.rs` | Puerto serie (termios en crudo), vista hex, BREAK |
| `rdp_client.rs` | RDP con IronRDP (TLS + NLA, sonido, portapapeles, unidades) |
| `vnc_client.rs` | VNC con vnc-rs (contraseña VNC o ARD) |
| `remote.rs` | Piezas comunes RDP/VNC: framebuffer, entrada, tablas de teclas |
| `zmodem.rs` | `sz`/`rz` sobre el hilo lector de la sesión |
| `script.rs` | Scripts de inicio «espera → escribe» |
| `term_options.rs` | Opciones de terminal por perfil (tema, fuente, log, campana…) |
| `profiles.rs` | Perfiles, carpetas y gateways en `~/.config/rusty/profiles.toml`; carpetas y gateways son contenedores del árbol, y una conexión sale por la cadena de gateways que tiene encima (`gateway_chain`) |
| `profile_editor.rs` | Editor modal de perfiles (el archivo más grande) |
| `sidebar.rs` | Barra lateral de perfiles y hosts de `~/.ssh/config` |
| `settings.rs` / `settings_dialog.rs` | Ajustes globales (`settings.toml`) y su hoja ⌘, |
| `state.rs` | Ventanas/pestañas abiertas en `~/.config/rusty/session.toml` |
| `config.rs` | `config.toml` antiguo, importado una vez a `profiles.toml` |
| `keychain.rs` | Contraseñas en el Llavero (servicio «Rusty», cuenta = id del perfil) |
| `cert_store.rs` | Certificados de cliente del Llavero de macOS (FNMT…) exportados para las VPN de la VM |
| `theme.rs` / `gradients.rs` | Temas de color y fondos de gradiente animados |
| `ui.rs`, `menu.rs`, `text_input.rs`, `icons.rs` | Primitivas de UI, menús contextuales, campo de texto, iconos SVG |
| `i18n.rs` | Idioma de la interfaz: macro `tr!`, traducciones de `locales/*.toml` |
| `ssh_tests.rs` | Test e2e con un servidor SSH/SFTP russh en localhost (`#[cfg(test)]`) |

### Archivos del usuario

Todo bajo `~/.config/rusty/`: `settings.toml`, `profiles.toml` (perfiles, carpetas y
gateways), `session.toml`, `snapshots/` (snapshots binarios de `libghostty-vt`),
`rdp_known_hosts`, `known_hosts.d/<gateway>` (y `config.toml` antiguo). SSH usa
`~/.ssh/config` y `~/.ssh/known_hosts`. La VM de gateways y los scripts de integración de
shell se guardan en `~/Library/Application Support/Rusty/`.

## Convenciones

- **Idioma**: la app está en **inglés** por defecto y en Ajustes › Comportamiento se elige
  otro idioma (de momento, español). Cada texto que ve el usuario (menús, diálogos, mensajes
  en el terminal) se escribe en inglés dentro de `tr!("…")` (`i18n.rs`); con argumentos,
  `tr!("Delete “{}”?", name)` o `tr!("Port {port}", port = p)`, sin especificadores de
  formato. Su traducción va en `locales/es.toml` (`"English" = "Español"`); el test
  `every_text_is_translated` falla si falta alguna. Un texto en una `const` se escribe en
  inglés y se traduce donde se muestra con `crate::i18n::tr(TEXTO)`. Nunca compares texto
  traducido (usa claves en inglés o enums). Al añadir un idioma: variante en `Lang`, su
  archivo en `locales/` y su línea en `Lang::table`. El README sigue en español; los
  comentarios y la documentación del código (`//!`, `///`) van en **inglés**.
- Cada módulo empieza con un comentario `//!` que explica su propósito; mantenlo al día.
- **Compatibilidad de configuración**: los campos nuevos en estructuras serializadas
  (`Profile`, `Settings`, opciones por tipo) llevan `#[serde(default)]` y, cuando aplica,
  `skip_serializing_if` (`Option::is_none`, `Vec::is_empty`, `is_default`), para que los
  TOML existentes sigan cargando y no se llenen de valores por defecto.
- Opciones nuevas de un perfil: modelo en el módulo del backend (p. ej. `SshOptions`,
  `TelnetOptions`) o en `term_options.rs` si son comunes, UI en `profile_editor.rs`, y
  documentarlas en el README.
- Un backend nuevo sigue el patrón `connect_session(...) -> Session`, informa su estado con
  `session::set_link` y usa `RECONNECT_HINT`/`wait_reconnect_choice` para reconectar.
- Tests unitarios en un `mod tests` al final de cada módulo; los e2e levantan servidores
  reales en localhost en vez de usar mocks.
- Formato con `cargo fmt` antes de hacer commit.

## Interfaz (diálogos y editores)

Antes de entregar un cambio de UI, ábrelo en la app (`cargo run --release`) y recorre cada
pestaña y cada modo; que compile y pasen los tests no basta. Comprueba:

- **Errores visibles**: el mensaje de error va en una barra fija sobre el pie del diálogo,
  fuera del cuerpo con scroll, y al validar se salta a la pestaña del campo que falla.
- **Estados coherentes en cualquier orden**: importar archivos en otro orden, cambiar de
  modo o reabrir un elemento guardado debe dejar etiquetas, placeholders y avisos correctos.
  Lo que se rellena solo (p. ej. la contraseña de un `.p12` exportado) no debe poder romperse
  editándolo a mano.
- **Teclado y foco**: todo campo nuevo se suscribe a `InputEvent` (Intro guarda, Escape
  cierra, escribir limpia el error), y al añadir una fila se enfoca su primer campo.
- **Listas y selectores**: en una superposición modal, sin scroll dentro de otro scroll; filtro
  si hay muchos elementos; Escape/clic fuera para cerrar; datos útiles (p. ej. caducidad).
  Toda acción tiene su contraria (Usar → Quitar), y los controles se desactivan mientras
  hay una tarea en curso (exportar, cargar, guardar).
- **Coherencia con `ProfileEditor`**: cada pestaña dentro de `section(...)`, mismos estilos
  de botón para la misma jerarquía, contadores en las pestañas, el scroll vuelve arriba al
  cambiar de pestaña (clave del cuerpo por pestaña) y la cabecera cabe en una fila.
- **Confirmación**: las acciones sin efecto visible (copiar…) muestran un aviso breve.

## VM de gateways (`vm/`)

Micro-VM Linux que aísla las VPN de los gateways. `vm/` es un workspace de Cargo aparte;
la app depende por ruta de `vm/vmm` (biblioteca: daemon, imagen, puente vsock), pero no de
`vm/agent`, que solo compila para Linux. Detalles en `vm/README.md`.

```bash
cd vm && cargo test                    # tests del agente y de rusty-vmm (Linux o macOS)
vm/image/build-all.sh                  # kernel + rootfs (solo Linux)
vm/image/test-e2e.py                   # e2e en QEMU
```

- `vm/agent` solo compila para Linux (corre dentro de la VM); `vm/vmm` ejecuta la VM solo en
  macOS, pero su puente, el daemon, la descarga de la imagen y la importación de `.conf`/`.ovpn`
  se prueban también en Linux.
- La imagen de la VM (`Image` + `rootfs.erofs`) y `gvproxy` se compilan y empaquetan
  directamente dentro de `Rusty.app` en `.github/workflows/release.yml` (no hay releases
  `vm-v*` separadas). En desarrollo local (`cargo run`), define `RUSTY_VM_IMAGE_DIR` apuntando
  a una carpeta con `Image` y `rootfs.erofs`.
- Licencias: la app es Apache-2.0 (`LICENSE`). `scripts/bundle.sh` mete los avisos de terceros
  en `Rusty.app/Contents/Resources/licenses/` y la release publica el código fuente de la
  parte GPL de la VM (`Rusty-<versión>-vm-sources.tar`); ver «Licencias» en `vm/README.md`. Un
  paquete nuevo en el rootfs o una dependencia con otra licencia deben seguir cubiertos.
- Los mensajes al usuario del agente y del daemon aún van en español (la app los muestra tal cual).
