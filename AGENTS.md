# AGENTS.md

Guía para agentes de IA (Claude Code, Codex, etc.) que trabajan en este repositorio.

## Qué es

Cefiro Terminal es un terminal nativo **solo para macOS** escrito en Rust: pestañas, divisiones y
ventanas con perfiles Local, SSH (con SFTP, redirecciones, ProxyJump, X11, agente), Telnet,
Serie, RDP, VNC, Proxmox VE y TrueNAS. La UI usa `gpui` (Metal), la emulación de terminal
`libghostty-vt` y SSH `russh`/`russh-sftp`. El manual (`docs/manual.md`, en español) describe todas las
funciones de cara al usuario; consúltalo antes de cambiar un comportamiento visible. El README es solo la
portada (qué es, descarga, enlaces y la captura `docs/images/cefiro-terminal.png`): breve, sin detalle de funciones.

## Comandos

```bash
cargo run --release          # ejecutar en desarrollo
cargo build --release        # compilar
cargo test                   # todos los tests (incluye e2e SSH/SFTP, Telnet, Serie y VNC en localhost)
cargo test <nombre>          # un test concreto
cargo fmt                    # formato (rustfmt.toml: max_width = 120)
cargo clippy --release       # lint
scripts/build-icon.sh        # regenera assets/CefiroTerminal.icns a partir de assets/icon.svg
scripts/bundle.sh            # crea dist/Cefiro Terminal.app firmada ad hoc
```

Tests opcionales (`#[ignore]`), contra servidores reales:

```bash
CEFIRO_TERMINAL_SSHD_PORT=2222 CEFIRO_TERMINAL_SSHD_KEY=~/.ssh/clave CEFIRO_TERMINAL_SSHD_CA=ca.pub cargo test real_openssh -- --ignored
CEFIRO_TERMINAL_RZSZ_BIN=~/.cargo/bin cargo test with_rzsz -- --ignored
CEFIRO_TERMINAL_RDP_SERVER="ruta/al/servidor cert.pem key.pem" cargo test against_ironrdp_server -- --ignored
```

Solo compila y se ejecuta en macOS (Metal, Llavero, `security-framework`, rutas como
`/System/Library/Fonts`). En Linux no se puede compilar ni probar la app.

## Arquitectura

Un único crate binario (`src/main.rs` declara todos los módulos). Edition 2024.

### Flujo general

1. `main.rs` carga ajustes, registra atajos y menús, y abre las ventanas (restaurando la
   sesión guardada).
2. `workspace.rs` es el contenido de una ventana: barra superior (pestañas y herramientas del
   panel activo con sus menús), árbol de paneles divididos (con una fila de título por panel),
   barra de estado del panel con foco, barra lateral, panel SFTP y modales. También
   guarda/restaura la sesión.
3. Cada panel es un `TerminalView` (o una vista de escritorio remoto) que dibuja un
   `Session`.
4. `session.rs` define `Session`: una instancia de `vt::Terminal` (`libghostty-vt`) alimentada por un flujo de
   bytes de algún backend. Hilos lector/escritor comunican con la UI mediante canales
   `flume` (`SessionEvent` hacia la UI, `BackendMsg` hacia el backend). El estado de
   conexión es un `Link` (`AtomicU8`: `LINK_CONNECTING`, `LINK_UP`, `LINK_DOWN`) y, mientras
   está caído, un `DownInfo` (`Session::down_info()`) con el motivo y lo que espera el
   backend.
5. Cada backend expone `connect_session(...) -> Session`: `ssh.rs`, `telnet.rs`,
   `serial.rs`, `rdp_client.rs`, `vnc_client.rs` (y `connect_session_with_snapshot` en
   `proxmox.rs` y `truenas.rs`); el shell local (PTY con `portable-pty`) está en `session.rs`.
6. El código async (SSH, RDP, Proxmox, TrueNAS) corre en un runtime tokio global: `ssh::runtime()`. El resto
   usa hilos `std::thread`.

### Módulos

| Módulo | Qué hace |
|---|---|
| `main.rs` | Arranque, menús de la app, fuentes del sistema |
| `workspace.rs` | Ventana: barra superior y sus menús (dividir, «⋯» de la sesión, ruta, botón «Actualizar», con texto solo si no estrecha la pestaña activa), pestañas, divisiones con filas de título, barra de estado del panel con foco, bienvenida, modales (la hoja de actualización y Ajustes › Actualizaciones, que abre Cefiro Terminal › Buscar actualizaciones…, esperan a que se cierre un editor: `open_update_sheet`, `open_updates_page`), guardar/restaurar sesión, reiniciar para actualizar (`restart_to_update`); marcas de sesiones abiertas para la barra lateral (`OpenSessions`) |
| `session_details.rs` | Hoja «Detalles de la sesión» (⌘I) de un panel: destino, ruta desde este Mac por sus gateways, estado, entrada, carpeta y perfil; copiar dirección |
| `terminal_view.rs` | Dibuja un `Session`; teclado, ratón, scroll, búsqueda, enlaces; banda de incidencia cuando cae la conexión, barra del escritorio remoto y su modo solo ver; `PaneStatus` para la barra de estado |
| `vt/` | Wrapper Rust seguro sobre `libghostty-vt` (C ABI 1.0, enlace estático vía `build.rs`): terminal, `RenderState`, búsqueda, selección, encoders de teclado/ratón y Kitty Graphics |
| `session.rs` | `Session`, PTY local, eventos, reconexión (`Link` y `DownInfo`: por qué cayó y qué espera), integración Zmodem/scripts/log |
| `shell_integration.rs` | Integración automática de shell local (`zsh`, `bash`, `fish`) con OSC 7 y OSC 133 |
| `secure_input.rs` | Entrada segura de macOS (`EnableSecureEventInput`/`DisableSecureEventInput`) balanceada |
| `keys.rs` | Pulsaciones gpui → bytes de terminal (xterm, Option como Meta) |
| `ssh.rs` | Cliente russh: autenticación, known_hosts, certificados, ProxyJump, runtime tokio |
| `ssh_config.rs` | Lector mínimo de `~/.ssh/config` (Host, comodines, Include) |
| `forward.rs` / `forwards_dialog.rs` | Redirecciones -L/-R/-D (cada una sabe si viene de la conexión o se añadió en la pestaña) y su diálogo en vivo |
| `proxy.rs` | SOCKS5, HTTP CONNECT y ProxyCommand |
| `gateway.rs` / `gateway_dialog.rs` | Gateways (proxy, salto SSH o VPN en la micro-VM) por los que salen perfiles y carpetas; `connect()` da el flujo a cada backend; `hops()`/`route_label()` dan la ruta («VPN → Bastión»); known_hosts por gateway; editor con páginas, ruta y, en una VPN guardada, sus registros |
| `vmd.rs` | Gateways VPN: arranca el daemon `cefiro-terminal --vmd` (crate `vm/vmm`), levanta el túnel con la configuración del Llavero y abre flujos dentro; estados para la barra lateral; reiniciar la VM (`restart`) y su carga (`stats`) |
| `vm_monitor.rs` | Sección Monitorización de Ajustes › Gateways VPN: CPU y memoria de la VM en el último minuto (`VmMonitor`) y sus dos gráficas, solo con la VM en marcha |
| `saml.rs` | Inicio de sesión SAML de los gateways VPN en el navegador del Mac (FortiGate, Cisco AnyConnect) |
| `logs_dialog.rs` | Registros de la VM de gateways: uno por túnel con su estado, y los del daemon, la consola y la red, en el idioma de la interfaz |
| `vm_text.rs` | Traduce los mensajes de la VM (`msg!` del agente y del daemon, en inglés) al mostrarlos: líneas de registro, errores y motivo de un túnel caído |
| `x11.rs` | Reenvío X11 hacia XQuartz |
| `sftp_panel.rs` | Panel SFTP lateral que reutiliza la conexión SSH de la pestaña: cabecera con cierre, ruta, acciones, barra de selección y transferencias fijas al pie con su host |
| `telnet.rs` | Cliente Telnet (ECHO, SGA, NAWS, TERMINAL-TYPE) |
| `serial.rs` | Puerto serie (termios en crudo), vista hex, BREAK |
| `rdp_client.rs` | RDP con IronRDP (TLS + NLA, sonido, portapapeles, unidades) |
| `vnc_client.rs` | VNC con vnc-rs (contraseña VNC o ARD) |
| `proxmox.rs` / `proxmox_view.rs` | Proxmox VE: API, consolas noVNC y `termproxy`, TOFU por gateway; Dashboard de servidor/clúster con filtros fijos y una acción visible por máquina (el resto en «⋯», energía con confirmación) |
| `truenas.rs` / `truenas_view.rs` | TrueNAS: API por WebSocket (JSON-RPC en `/api/current` o la antigua `/websocket`), VMs (`vm.*`), contenedores (`virt.instance.*` en 25.04/25.10, `container.*` desde 27) y apps (`app.*`); consola serie, shells y shell del sistema por `/websocket/shell` con token de un uso, VNC directo al puerto de la VM; Dashboard de servidor como el de Proxmox (SPICE en el navegador) |
| `web.rs` | Transporte común de Proxmox y TrueNAS: TLS con TOFU por gateway (`Service` dice el producto y su archivo de huellas), HTTP/1.1 keep-alive y cliente WebSocket (`WsConn::read_msg` es cancel-safe para `select!`; `UpgradeRefused` al no recibir `101`) |
| `remote.rs` | Piezas comunes RDP/VNC: framebuffer, entrada (y qué deja pasar el modo solo ver), tablas de teclas |
| `zmodem.rs` | `sz`/`rz` sobre el hilo lector de la sesión |
| `script.rs` | Scripts de inicio «espera → escribe» |
| `term_options.rs` | Opciones de terminal por perfil (tema, fuente, log, campana…) |
| `profiles.rs` | Perfiles, carpetas y gateways en `~/.config/cefiro-terminal/profiles.toml`; carpetas y gateways son contenedores del árbol, y una conexión sale por la cadena de gateways que tiene encima (`gateway_chain`) |
| `profile_editor.rs` | Editor modal de perfiles (el archivo más grande): rail de secciones según el protocolo, selector de protocolo, ruta heredada, validación que salta al campo; también el diálogo de carpetas |
| `sidebar.rs` | Barra lateral de perfiles y hosts de `~/.ssh/config`: filas compactas o detalladas (`sidebar_compact`), marcas de sesión abierta/activa de su ventana (`OpenSessions`), conexión rápida en la búsqueda y pie con botón de creación y Ajustes |
| `settings.rs` / `settings_dialog.rs` | Ajustes globales (`settings.toml`) y su hoja ⌘, (con vista previa del terminal en Apariencia y Tipografía, la página Actualizaciones con su Comprobar ahora (`check_now`, que también pulsa Cefiro Terminal › Buscar actualizaciones…) y, en Gateways VPN, reiniciar o apagar la VM y su monitorización) |
| `state.rs` | Ventanas/pestañas abiertas en `~/.config/cefiro-terminal/session.toml`; marca `restore-once` para restaurarlas tras actualizar |
| `updater.rs` | Actualizaciones desde las releases de GitHub: comprobar (`/usr/bin/curl` sin su configuración), descargar a `$TMPDIR/cefiro-terminal-update` (se reanuda y se corta al salir; nunca en una compilación de desarrollo), verificar (SHA-256 de la API y/o del `.sha256`, `codesign` con requisito anclado al Team ID de la instalada, entitlement de virtualización), preparar la copia y, al instalar (`install_blocking`), comprobarla otra vez, sustituir el bundle con `renamex_np(RENAME_SWAP)` y solo entonces parar la VM (`vmd::stop_for_update`; si no para, se deshace el cambio); reabrir con `relaunch`. Una tarea a la vez, con la última petición en cola (`busy()`); `prereleases_changed()` al cambiar ese ajuste; estado global (`state()`/`generation()`) para la UI |
| `update_dialog.rs` | Hoja «Actualización de software»: versión nueva, fecha en el idioma de la interfaz, notas de la release (Markdown simplificado como lo lee GitHub), progreso, Descargar / Cancelar / Reiniciar para actualizar (desactivados mientras corre otra tarea), Salir de Cefiro Terminal si no pudo reabrirse, bloqueos (instalar a mano desde GitHub); cerrarla no detiene nada. También lo que muestran el botón «Actualizar» de la barra superior (`offer`) y Ajustes (`status`, `last_checked`) |
| `config.rs` | `config.toml` antiguo, importado una vez a `profiles.toml` |
| `keychain.rs` | Contraseñas en el Llavero (servicio «Cefiro Terminal», cuenta = id del perfil) |
| `cert_store.rs` | Certificados de cliente del Llavero de macOS (FNMT…) exportados para las VPN de la VM |
| `theme.rs` / `gradients.rs` | Temas de color y fondos de gradiente animados; tokens de la interfaz (`chrome_bg`, `surface_elevated`, `hairline`, `accent_text`, `on_accent`…) |
| `ui.rs`, `menu.rs`, `text_input.rs`, `icons.rs` | Primitivas de UI (botones, hojas con `sheet_title_bar`/`nav_rail`/`error_bar`/`sheet_footer`, `status_dot`…), menús contextuales (iconos, marcas, rótulos; `context_menu_at` los ancla a un botón), campo de texto (con icono opcional y hueco para controles superpuestos), iconos SVG |
| `i18n.rs` | Idioma de la interfaz: macro `tr!`, traducciones de `locales/*.toml` (y las de la VM en `locales/vm/`) |
| `ssh_tests.rs` | Test e2e con un servidor SSH/SFTP russh en localhost (`#[cfg(test)]`) |

### Archivos del usuario

Todo bajo `~/.config/cefiro-terminal/`: `settings.toml`, `profiles.toml` (perfiles, carpetas y
gateways), `session.toml`, `snapshots/` (snapshots binarios de `libghostty-vt`),
`rdp_known_hosts`, `proxmox_known_hosts`, `truenas_known_hosts`, `known_hosts.d/<gateway>`,
`restore-once` (y `config.toml` antiguo). SSH usa `~/.ssh/config` y `~/.ssh/known_hosts`.
La VM de gateways y los scripts de integración de shell se guardan en
`~/Library/Application Support/Cefiro Terminal/`; las actualizaciones descargadas, en
`$TMPDIR/cefiro-terminal-update/`.

## Convenciones

- **Idioma**: la app está en **inglés** por defecto y en Ajustes › Comportamiento se elige
  otro idioma (de momento, español). Cada texto que ve el usuario (menús, diálogos, mensajes
  en el terminal) se escribe en inglés dentro de `tr!("…")` (`i18n.rs`); con argumentos,
  `tr!("Delete “{}”?", name)` o `tr!("Port {port}", port = p)`, sin especificadores de
  formato. Su traducción va en `locales/es.toml` (`"English" = "Español"`); el test
  `every_text_is_translated` falla si falta alguna. Un texto en una `const` se escribe en
  inglés y se traduce donde se muestra con `crate::i18n::tr(TEXTO)`. Nunca compares texto
  traducido (usa claves en inglés o enums). Al añadir un idioma: variante en `Lang`, su
  archivo en `locales/` y en `locales/vm/`, y su línea en `Lang::table` y en `Lang::vm_table`.
  El README y el manual siguen en español; los
  comentarios y la documentación del código (`//!`, `///`) van en **inglés**.
- Cada módulo empieza con un comentario `//!` que explica su propósito; mantenlo al día.
- **Compatibilidad de configuración**: los campos nuevos en estructuras serializadas
  (`Profile`, `Settings`, opciones por tipo) llevan `#[serde(default)]` y, cuando aplica,
  `skip_serializing_if` (`Option::is_none`, `Vec::is_empty`, `is_default`), para que los
  TOML existentes sigan cargando y no se llenen de valores por defecto.
- Opciones nuevas de un perfil: modelo en el módulo del backend (p. ej. `SshOptions`,
  `TelnetOptions`) o en `term_options.rs` si son comunes, UI en `profile_editor.rs`, y
  documentarlas en el manual (`docs/manual.md`).
- Un backend nuevo sigue el patrón `connect_session(...) -> Session`, informa su estado con
  `session::set_link` y usa `RECONNECT_HINT`/`wait_reconnect_choice` para reconectar. Además
  dice por qué cae el enlace: justo tras `set_link(LINK_DOWN)` y antes de imprimir el error,
  `session::set_down(&down, Some(DownInfo::new(motivo, was_up, espera)))` sobre
  `session.down`, donde `DownWait` es `Choice` (R/Intro o Esc), `AutoRetry` (cuenta atrás de
  `AUTO_RECONNECT_HINT`) o `Device` (serie esperando al dispositivo); `set_down_wait` lo pasa
  a `Choice` si se cancela la espera, y `set_down(&down, None)` lo limpia en cada
  `LINK_CONNECTING`. No lo pone al cerrarse limpiamente. La banda de incidencia del panel y
  sus botones dependen de ello.
- Tests unitarios en un `mod tests` al final de cada módulo; los e2e levantan servidores
  reales en localhost en vez de usar mocks.
- Formato con `cargo fmt` antes de hacer commit.

## Interfaz (diálogos y editores)

Antes de entregar un cambio de UI, ábrelo en la app (`cargo run --release`) y recorre cada
pestaña y cada modo; que compile y pasen los tests no basta. Comprueba:

- **Errores visibles**: el mensaje de error va en `ui::error_bar`, fijo sobre el pie del
  diálogo y fuera del cuerpo con scroll, y al validar se salta a la sección del campo que
  falla y se enfoca ese campo.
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
- **Coherencia con `ProfileEditor`**: hoja `ui::sheet_frame` con `ui::sheet_title_bar` (icono,
  título y `ui::sheet_close_btn`; en un editor, la × pasa por el mismo aviso de cambios sin
  guardar que Cancelar y Esc), las secciones en un rail a la izquierda
  (`ui::nav_rail`/`ui::nav_item`) con contadores y solo las que aplican, y pie
  `ui::sheet_footer`; así son también Ajustes y el editor de gateways. Cada sección dentro de
  `section(...)`, mismos estilos de botón para la misma jerarquía, el scroll vuelve arriba al
  cambiar de sección (clave del cuerpo por sección) y la cabecera cabe en una fila.
- **Colores del tema**: nada de colores fijos. Usa los tokens de `theme.rs` (`chrome_bg`,
  `surface_elevated`, `surface_input`, `hairline`, `accent_text`, `on_accent`) y
  `t.ansi[2]`/`[3]`/`[1]` para ok/aviso/error, y compruébalo en temas claros, de gradiente y
  con opacidad < 1.
- **Confirmación**: las acciones sin efecto visible (copiar…) muestran un aviso breve
  (`ui::notice_pill` o la etiqueta del botón, p. ej. «¡Copiado!»).

## VM de gateways (`vm/`)

Micro-VM Linux que aísla las VPN de los gateways. `vm/` es un workspace de Cargo aparte;
la app depende por ruta de `vm/vmm` (biblioteca: daemon, imagen, puente vsock), pero no de
`vm/agent`, que solo compila para Linux. Detalles en `vm/README.md`.

```bash
cd vm && cargo test                    # tests del agente y de cefiro-terminal-vmm (Linux o macOS)
vm/image/build-all.sh                  # kernel + rootfs (solo Linux)
vm/image/test-e2e.py                   # e2e en QEMU
```

- `vm/agent` solo compila para Linux (corre dentro de la VM); `vm/vmm` ejecuta la VM solo en
  macOS, pero su puente, el daemon, la descarga de la imagen y la importación de `.conf`/`.ovpn`
  se prueban también en Linux.
- La imagen de la VM (`Image` + `rootfs.erofs`) y `gvproxy` se compilan y empaquetan
  directamente dentro de `Cefiro Terminal.app` en `.github/workflows/release.yml` (no hay releases
  `vm-v*` separadas). En desarrollo local (`cargo run`), define `CEFIRO_TERMINAL_VM_IMAGE_DIR` apuntando
  a una carpeta con `Image` y `rootfs.erofs`.
- Licencias: la app es Apache-2.0 (`LICENSE`). `scripts/bundle.sh` mete los avisos de terceros
  en `Cefiro Terminal.app/Contents/Resources/licenses/` (crates: `scripts/third-party-licenses.py`;
  módulos Go de `gvproxy`: `scripts/go-licenses.py`, que falla si alguno no trae licencia) y la release publica el código fuente de la
  parte GPL de la VM (`Cefiro-Terminal-<versión>-vm-sources.tar`); ver «Licencias» en `vm/README.md`. Un
  paquete nuevo en el rootfs o una dependencia con otra licencia deben seguir cubiertos.
- Los mensajes al usuario del agente y del daemon se escriben en inglés dentro de `msg!("…")`
  (es `format!`, pero con `{}` o `{nombre}` sin especificadores y con palabras además de los
  huecos; uniones como `"{}: {}"` van con `format!`) y su traducción va en
  `locales/vm/es.toml`. La app los traduce al mostrarlos (`vm_text.rs`), así que los registros
  siguen el idioma sin reiniciar la VM ni regenerar la imagen; el test
  `every_vm_message_is_translated` falla si falta o sobra alguno. Los de `vpn.rs` y `saml.rs`
  (editor de gateways, inicio de sesión SAML) aún van en español.
