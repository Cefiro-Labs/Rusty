# Rusty

Terminal nativa para macOS escrita en Rust (gpui + libghostty-vt + russh), con perfiles
Local, SSH, Telnet, Serie, RDP, VNC y Proxmox VE, carpetas y SFTP.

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
| ⌘W | Cerrar panel / pestaña (pregunta si hay algo en marcha) |
| ⌘D / ⇧⌘D | Dividir a la derecha / abajo |
| ⇧⌘↵ | Maximizar / restaurar el panel dividido activo |
| ⌥⌘= | Igualar tamaños de los paneles divididos (también doble clic en el separador) |
| ⌘[ / ⌘] | Panel anterior / siguiente |
| ⇧⌘[ / ⇧⌘], ⌃Tab | Pestaña anterior / siguiente |
| ⌘1…⌘9 | Ir a la pestaña N (⌘9 = última) |
| ⌘P | Buscar host / conectar a `user@host[:puerto]` |
| ⌘B | Mostrar / ocultar barra lateral |
| ⇧⌘F | Panel SFTP de la pestaña SSH activa |
| ⌘F | Buscar en el terminal (↑/Intro = más antiguo, ↓ = más reciente, Esc cierra) |
| ⌘↑ / ⌘↓ | Saltar al prompt anterior / siguiente (OSC 133) |
| ⇧⌘O | Seleccionar la salida del último comando (o clic derecho sobre una salida) |
| ⌘+ / ⌘- / ⌘0 | Aumentar / reducir / restablecer el tamaño de letra del panel |
| ⇧⌘L | Activar / desactivar el modo solo lectura del panel |
| ⌘, | Ajustes |
| ⌘M / ⌘H / ⌥⌘H | Minimizar / ocultar Rusty / ocultar las demás apps |
| ⌘C / ⌘V / ⌘A / ⌘K | Copiar / pegar / seleccionar todo / limpiar |
| ⇧⌘B | Enviar BREAK por el puerto serie |
| ⌘ + clic | Abrir enlace (URLs y enlaces OSC 8) |
| ⇧ + ratón | Seleccionar aunque la app capture el ratón (vim, htop) |
| ⌥ + arrastrar | Selección en bloque |
| ↑ ↓ ← → Intro | En la barra lateral: moverse, plegar/desplegar carpetas, conectar |
| ↑ ↓ Intro Esc | En un menú contextual: elegir opción |

## Pestañas, paneles y ventanas

- Arrastra una pestaña para reordenarla; doble clic para renombrarla; **×** para cerrarla.
  Doble clic en la zona libre de la barra superior para maximizar o restaurar la ventana.
- Clic derecho en una pestaña: renombrar, color, duplicar, mover a otra ventana o a una
  nueva, cerrar las demás / las de la derecha.
- Si hay muchas pestañas, la barra se desplaza; la activa siempre queda a la vista. Un punto
  ámbar en el icono indica que la conexión se está estableciendo y uno rojo que se ha caído.
- Arrastra el separador entre paneles para cambiar su tamaño, o haz doble clic (o **⌥⌘=**)
  para igualar las divisiones. **⇧⌘↵** maximiza temporalmente el panel activo. Los paneles sin
  foco se atenúan un poco (se desactiva en Ajustes → Apariencia).
- **Modo solo lectura** (**⇧⌘L** o menú contextual): bloquea teclado, pegado y clics al PTY
  mientras sigues pudiendo seleccionar, copiar, buscar y hacer scroll.
- **Pegado seguro**: antes de pegar varias líneas, comandos con salto de línea sin *bracketed
  paste* o texto con secuencias de escape peligrosas (`\e[201~`), Rusty muestra una vista previa
  para confirmar (**Intro**) o cancelar (**Esc**).
- **Progreso y notificaciones**: las barras de progreso OSC 9;4 aparecen en el panel y en su
  pestaña, y las notificaciones OSC 9 / 777 se muestran como notificaciones nativas de macOS.
- El historial en reposo se comprime automáticamente en segundo plano con LZ4.
- La barra lateral y el panel SFTP se redimensionan arrastrando su borde.
- Clic derecho en el terminal: si hay texto seleccionado lo copia (y limpia la selección); si
  no, pega. **⇧ + clic derecho** o **⌘ + clic derecho** abre siempre el menú contextual (copiar,
  pegar, buscar, dividir, SFTP, limpiar, cerrar); también puede ponerse el menú como acción por
  defecto en Ajustes → Comportamiento.
- **Integración automática de shell** (`zsh`, `bash` y `fish`, activada por defecto en
  Ajustes → Comportamiento): inyecta seguimiento de carpeta OSC 7 y marcas de prompt OSC 133
  sin modificar `~/.zshrc` ni `~/.bashrc`. Permite saltar entre prompts (**⌘↑** / **⌘↓**),
  seleccionar la salida de un comando (**⇧⌘O** o clic derecho) y recibir una notificación
  nativa de macOS al terminar comandos largos en pestañas sin foco.
- **Entrada segura automática**: al escribir contraseñas en un PTY local (`sudo`, `ssh`,
  `passwd`…) o en los prompts de Rusty (SSH, VNC, RDP, VPN), se activa automáticamente el
  *Secure Keyboard Input* de macOS (`EnableSecureEventInput`) y se libera al salir o perder foco.
- Al reabrir Rusty vuelven las ventanas (con su posición y tamaño), pestañas, divisiones y
  **el contenido de la pantalla e historial** (snapshots binarios de `libghostty-vt` en
  `~/.config/rusty/snapshots/`, los shells locales en su carpeta y las SSH reconectadas). Se
  desactiva en Ajustes.
- Si una conexión SSH, Telnet o serie se cae, la pestaña no se cierra: **R** o **Intro**
  reconecta y **Esc** cierra la pestaña. Las demás teclas se ignoran.
- Antes de cerrar un panel, pestaña o ventana, o de salir, Rusty pregunta si hay un programa
  en marcha en un shell local o una conexión abierta. Se desactiva en Ajustes → Comportamiento.

## Ajustes (⌘,)

34 temas: 14 de color fijo (Rusty, Obsidian, Catppuccin Mocha/Latte, Dracula, Nord,
Gruvbox, Solarized, One Dark, Tokyo Night…) y 20 con fondo de gradiente animado, con modo
automático **Claro/Oscuro siguiendo macOS** (eligiendo un tema distinto para cada modo).
Además: **contraste mínimo WCAG** (3:1, AA 4.5:1, AAA 7:1), fuente, tamaño, interlineado,
cursor, opacidad con desenfoque, copiar al seleccionar, **ocultar puntero al escribir**,
clic derecho, reabrir sesión con historial, historial, integración automática de shell,
avisos tras comandos largos, confirmar antes de cerrar y **Option como tecla Meta** (⌥B,
⌥F… envían Esc + tecla, útil en bash, zsh y emacs). Se aplican al momento y se guardan en
`~/.config/rusty/settings.toml`.

**Idioma**: la interfaz está en inglés por defecto; en Ajustes › Behavior › Language se cambia
a español (los menús de la barra se actualizan en un par de segundos).

## Perfiles y carpetas

La barra lateral muestra tus perfiles en carpetas (que pueden anidarse) y, aparte, los
`Host` de `~/.ssh/config`.

- **+ Carpeta**, **+ Gateway** y **+ Conexión** abajo (en la carpeta o el gateway
  seleccionado). Arrastra conexiones, carpetas y gateways para moverlos. Lo plegado se
  recuerda.
- Clic derecho en un perfil: conectar, editar, duplicar, color, borrar. En una carpeta:
  nueva conexión, gateway o subcarpeta, renombrar, borrar (su contenido pasa a la carpeta
  superior).
  En un host de `~/.ssh/config`: **Guardar como conexión…**.
- El editor avisa si cierras con cambios sin guardar.
- Clic selecciona, doble clic (o Intro) abre una pestaña. ⌘P busca entre todos.

| Tipo | Campos |
|---|---|
| Local | shell, argumentos, carpeta inicial, variables de entorno; arranque en su pestaña |
| SSH | host (o alias de `~/.ssh/config`), puerto, usuario, autenticación, clave, ProxyJump, guardar contraseña |
| Telnet | host, puerto |
| Serie | dispositivo (`/dev/cu.*`, detectados automáticamente), baudios; puerto y texto en sus pestañas |
| VNC / RDP | host, puerto, usuario, dominio (RDP), guardar contraseña; pantalla y control en sus pestañas |
| Proxmox VE | host, puerto (`8006`), token API o usuario+contraseña (2FA), nodo, recurso (QEMU/LXC/Nodo), VMID, consola (`noVNC` o `Terminal`) y selector **Cargar VMs…** |

Se guardan en `~/.config/rusty/profiles.toml`; los hosts del antiguo `config.toml` se
importan la primera vez.

### Gateways

Un gateway es el sitio por el que salen las conexiones de un perfil en vez de salir del
Mac: un proxy **SOCKS5** o **HTTP CONNECT** (`[usuario:clave@]host:puerto`), un
**comando** que conecta su entrada y salida con el destino (`%h %p %r`, como
`ProxyCommand`) o un **salto SSH** (alias de `~/.ssh/config`, `usuario@host[:puerto]` o una
cadena `a,b`, como `ssh -J`). Sirve para SSH (también para el primer salto de ProxyJump y
para SFTP), Telnet, VNC, RDP y Proxmox VE.

- Un gateway es una carpeta más del árbol: **todo lo que cuelga de él sale por él**, sin
  elegir nada en el editor de la conexión. Clic derecho en un gateway › **Nueva conexión
  aquí…**, **Nuevo gateway aquí…** o **Nueva carpeta aquí…**, o arrastra cosas encima.
  Las carpetas que hay dentro de un gateway también salen por él.
- **+ Gateway** abajo, o clic derecho › **Nuevo gateway…**. El editor empieza por el tipo:
  **VPN** o **Salto** (proxy, comando o salto SSH), y debajo los clientes de ese tipo.
- **Gateways anidados**: un gateway dentro de otro sale por él. Por ejemplo, un salto SSH
  dentro de una VPN, o un proxy al que solo se llega desde una máquina de salto. Un gateway
  de tipo comando no puede ir dentro de otro (corre en el Mac), y una VPN tampoco, de
  momento: la VPN arranca en la micro-VM y aún no sabe salir por otro gateway.
- Dentro de un gateway solo hay conexiones remotas: la terminal local y el puerto serie no
  aparecen al crear una conexión ahí, ni se pueden arrastrar dentro.
- La pestaña lleva una etiqueta con el nombre del gateway.
- El nombre del servidor se resuelve en el gateway, nunca con el DNS del Mac.
- Una conexión cuyo gateway se ha borrado a mano en `profiles.toml` no conecta en directo:
  da error hasta que la mueves. Borrar un gateway desde la barra lateral sube un nivel lo
  que contenía, que deja de salir por él.
- Las versiones anteriores elegían el gateway en el perfil o en la carpeta. Al abrir
  `profiles.toml`, cada elección se convierte en su sitio en el árbol: la carpeta o el
  perfil pasa a colgar de ese gateway, y el gateway ocupa el lugar del primero que se mueve.
- Las claves de los servidores alcanzados por un gateway se guardan aparte, porque la misma
  dirección puede ser otra máquina en la red de cada gateway: SSH en
  `~/.config/rusty/known_hosts.d/<id>` y RDP en `rdp_known_hosts` con el prefijo
  `gw/<id>/`. La primera conexión por un gateway vuelve a preguntar por la huella aunque el
  servidor ya estuviera en `~/.ssh/known_hosts`. Las CA (`@cert-authority`) y las claves
  revocadas de `~/.ssh/known_hosts` siguen valiendo.
- Si el perfil SSH tiene además su propio proxy o `ProxyCommand`, manda el gateway.
- VNC no cifra: desde el gateway hasta el servidor el tráfico va en claro.

#### Gateways VPN

Un gateway también puede ser una **VPN** (WireGuard, OpenVPN, Cisco AnyConnect,
GlobalProtect, Ivanti/Pulse, Fortinet, F5, Array o IPsec IKEv2/IKEv1) que Rusty conecta dentro
de una pequeña máquina virtual Linux propia (Virtualization.framework, solo Mac con Apple
silicon). Así puedes tener a la vez las VPN de varios clientes, aunque usen las mismas
subredes, y ninguna toca la red del Mac: ni rutas, ni DNS, ni interfaces nuevas.

El editor de cada VPN tiene pestañas, como el de perfiles: **General** (nombre, ubicación,
color y desconexión por inactividad) y las de cada tipo, con lo que permite el cliente oficial:

- *WireGuard* (como la app oficial): **Interfaz** con clave privada (**Generar** crea un
  par nuevo y se muestra la clave pública para copiarla), direcciones, DNS, MTU y puerto;
  **Pares** con clave pública, IP permitidas, endpoint, clave precompartida y keepalive,
  para añadir o quitar. **Importar archivo…** (un `.conf`) o **Pegar** rellena los campos;
  se guarda lo que ves.
- *OpenVPN* (como OpenVPN Connect): **Perfil** con el `.ovpn` importado o pegado (los
  archivos que menciona, `ca`, `cert`, `key`, `tls-auth`…, se incorporan), usuario,
  contraseña y la contraseña de la clave privada si está cifrada. **Conexión** sustituye
  el servidor y el protocolo (UDP/TCP) del perfil, el tiempo de espera, el MTU o ignora el
  IPv6 del servidor. **Seguridad**: TLS mínimo, cifrados antiguos (BF-CBC) y compresión.
- *Cisco · GlobalProtect · Ivanti…* (openconnect): **Servidor** con el protocolo (Cisco
  AnyConnect, GlobalProtect, Ivanti/Pulse, Juniper, Fortinet, F5 o Array), el grupo y el
  grupo de usuario (*portal* o *gateway* en GlobalProtect). **Autenticación**: usuario y
  contraseña o SAML, **token OTP** (con la semilla TOTP/HOTP, Rusty genera los códigos
  como el autenticador del móvil) y **certificado de cliente** (`.p12`, `.pfx` o `.pem`).
  **Seguridad**: huella del certificado del servidor (`pin-sha256:…`) y cifrados antiguos.
  **Avanzado**: sistema operativo y versión que se comunican al servidor (para políticas
  HIP), User-Agent, nombre del equipo, solo TLS (sin DTLS), MTU y sin IPv6.
- *FortiGate* (openfortivpn, como FortiClient): **Servidor** (`vpn.empresa.com:10443`) y
  *realm*. **Autenticación**: usuario y contraseña o SAML, escribir el código de
  FortiToken en vez de esperar el push, y certificado de cliente (PEM y su clave).
  **Seguridad**: huella SHA-256 del certificado si no es de una CA reconocida
  (openfortivpn la muestra en el registro al rechazarlo), TLS mínimo, nivel de seguridad 1
  de OpenSSL y protocolos antiguos para FortiOS viejos.
- **SAML (navegador)**: en *FortiGate* y en *Cisco AnyConnect*, elige *SAML (navegador)*
  si la VPN inicia sesión con el proveedor de identidad de la empresa (Entra ID, Okta…).
  Al conectar, Rusty abre la página de inicio de sesión en tu navegador y, al terminar,
  recoge la sesión y conecta la VPN dentro de la VM; tienes 3 minutos. El FortiGate debe
  redirigir a `127.0.0.1:8020` (su `saml-redirect-port` por defecto) y el Cisco ASA o FTD
  debe tener `saml external-browser` en el grupo. Los puertos 8020 y
  29786 del Mac deben estar libres mientras inicias sesión.
- *IPsec* (strongSwan): **IKEv2** como la VPN IKEv2 de macOS (usuario y contraseña EAP,
  certificado `.p12` o clave compartida) o **IKEv1 · Cisco IPSec** (nombre de grupo, clave
  del grupo, usuario y contraseña XAuth, para ASA, Meraki y muchos firewalls). Identidad
  del servidor y local, CA propia o las del sistema y, en **Avanzado**, propuestas IKE y
  ESP, intervalo DPD, MOBIKE y las redes que van por el túnel (vacío: todo).
- **Certificado electrónico**: en *Cisco · GlobalProtect · Ivanti…* (todos sus
  protocolos), *FortiGate*, *IPsec* y *OpenVPN*, **Elegir del Llavero…** lista los
  certificados con clave privada instalados en el Mac (FNMT, el de la empresa…) y usa el
  que elijas; también se puede importar un archivo (`.p12`, `.pfx` o `.pem`). macOS pide
  permiso para exportarlo una vez: Rusty lo guarda en su entrada del Llavero, porque la
  VPN corre en la VM y no ve el Llavero. Se combina con usuario y contraseña cuando el
  servidor pide ambos (en IPsec, método *Certificado + usuario*). Al renovar el
  certificado, vuelve a elegirlo. Los certificados en tarjeta (DNIe) o instalados como no
  exportables no se pueden usar todavía: su clave no puede salir de la tarjeta.
- **OTP y push**: si la VPN pide un código de un solo uso, un segundo factor o confirmar
  un *push*, la pregunta aparece en la pestaña que está conectando: escribe el código (o
  `push`, según lo que pida el servidor) e Intro. Ctrl-C cancela la conexión.
- La configuración, las contraseñas, las semillas de token, las claves y los certificados
  se guardan en el **Llavero** (`gateway:<id>`), nunca en `profiles.toml`.
- La VPN se conecta sola la primera vez que abres un perfil que sale por ella; la pestaña
  muestra el progreso. La barra lateral indica si está *conectando*, *conectada* o
  *caída*, y la etiqueta de la pestaña se pone roja si el túnel cae. Clic derecho ›
  **Desconectar la VPN**.
- El menú **Gateways** lista las VPN con su estado para conectarlas (en una pestaña que
  pide el OTP si hace falta y se cierra sola al conectar) o desconectarlas.
- **Desconectar si no se usa**: en el gateway, el tiempo (15 min, 1 h, 4 h, 8 h o nunca)
  tras el que la VPN se desconecta si no queda ninguna conexión abierta por ella. Vuelve a
  conectar sola al abrir un perfil que la use.
- Al despertar el Mac o cambiar de red (otra wifi, cable, hotspot), la VM se pone en hora
  y renueva los túneles: WireGuard cambia de puerto y openconnect y OpenVPN reconectan
  sin esperar a que caduquen. Un túnel muerto se detecta en unos 30 segundos.
- **Kill switch**: las conexiones de un gateway VPN solo pueden salir por su túnel. Si el
  túnel cae, fallan en vez de salir por tu red normal. Los nombres se resuelven con el DNS
  que da la VPN.
- La VM arranca en menos de un segundo, usa unos 60 MB de memoria con varias VPN y sigue
  en marcha al cerrar Rusty mientras haya VPN conectadas; sin ellas se apaga sola a los
  diez minutos. **Ajustes › Gateways VPN** muestra su estado, permite apagarla, ver los
  registros y cambiar procesadores y memoria.
- La primera vez Rusty descarga la imagen de la VM (unos 39 MB) de las *releases* del
  repositorio y comprueba su SHA-256. Mientras el repositorio sea privado necesita un
  token: el de `gh auth login` o la variable `GITHUB_TOKEN`. También necesita `gvproxy`,
  que ya trae podman (`brew install podman`).
- Al ejecutar con `cargo run`, la primera vez Rusty se copia a
  `~/Library/Application Support/Rusty/bin/rusty-vmd` y se firma con el permiso de
  virtualización; `scripts/bundle.sh` firma la app con ese permiso directamente.
- Registros, sockets e imágenes: `~/Library/Application Support/Rusty/vm/`.

### Local

- **Arranque**: un comando que se escribe al abrir (`htop`, `tmux attach`…), shell de
  inicio de sesión o no (`-l`), abrir en la carpeta de la pestaña actual y qué hacer al
  terminar la shell: cerrar, cerrar solo si no hubo error o dejarla abierta para leer el
  último mensaje (Intro o Esc la cierra).

### Pestaña Terminal (Local, SSH, Telnet y serie)

- **Tema** propio del perfil (por ejemplo, uno rojizo para producción), **fuente** y
  **tamaño de letra**.
- **Palabras resaltadas** en toda la salida (`error, warning…`, sin importar mayúsculas).
- **Campana**: nada, sonido o destello.
- **Historial** propio (líneas guardadas por encima de la pantalla).
- Borrar envía **^H** en vez de DEL, para equipos antiguos.
- **Registro**: guarda lo que se ve en un archivo de texto sin colores, uno por pestaña,
  en `~/Documents/Rusty/Registros` o la carpeta que elijas.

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
- **Red**: keepalive (o ninguno), tiempo máximo para conectar y compresión zlib.
- **Seguridad**: qué hacer con una clave de host nueva (preguntar, aceptarla o rechazarla),
  probar solo la clave elegida (`IdentitiesOnly`) y permitir algoritmos antiguos (SHA-1,
  CBC) para equipos viejos.
- **Sesión**: reconectar sola si se corta, `TERM` y variables de entorno remotas (el
  servidor debe aceptarlas con `AcceptEnv`). Para abrir un programa en vez de la shell,
  escríbelo en «Shell».

### Telnet

Qué envía Intro (CR NUL, CR+LF, LF o CR), eco local (no, siempre o solo si el servidor no
lo hace), el tipo de terminal que se anuncia, modo crudo (TCP sin negociar nada, para
consolas de servidores de terminales) y reconectar sola si se corta.

### Serie

- **Puerto**: bits de datos (5–8), paridad (ninguna, par, impar), bits de parada (1 o 2),
  control de flujo (RTS/CTS o XON/XOFF), DTR y RTS al abrir (desactívalos si la placa se
  reinicia al conectar) y volver a abrir el puerto sola cuando se reconecta el USB.
- **Texto**: qué envía Intro (CR, LF o CR+LF), salto de línea al recibir LF, eco local,
  pausas entre caracteres y entre líneas al pegar, vista hexadecimal y hora en cada línea.
- **BREAK**: ⇧⌘B o Edición › Enviar BREAK.

### Script de inicio de sesión

En cualquier perfil: pares «espera → escribe». Rusty mira la salida (sin colores) y cuando
aparece el texto (o `/regex/` si va entre barras; vacío = en cuanto empiece) escribe la
respuesta y pulsa Intro. Admite `\n \t \e`. Sirve para menús, `sudo -i`, `cd`, etc.
Se guarda en texto plano en `profiles.toml`: para contraseñas mejor el Llavero.

### Escritorio remoto: RDP y VNC

Perfiles de tipo **RDP** (Windows; IronRDP) y **VNC** (vnc-rs). El panel muestra primero la
consola de conexión (contraseña, huella del servidor) y, al conectar, se convierte en el
escritorio remoto, ajustado al panel. Al pasar el ratón sobre la imagen remota (salvo en modo
solo ver), el puntero local de macOS se oculta para ver únicamente el del escritorio remoto.
Las pestañas, divisiones y la restauración de sesión funcionan igual que con un terminal.

- **RDP**: TLS + NLA (CredSSP/NTLM). La primera vez muestra la huella SHA-256 de la clave
  del servidor y la recuerda en `~/.config/rusty/rdp_known_hosts`. En la pestaña
  **Opciones** del perfil:
  - **Pantalla**: resolución ajustada a la ventana (y que la sigue al redimensionar) o fija
    (1280×720 … 3840×2160, o personalizada), optimizar para Retina, escala de Windows
    (automática o 100–300 %) y calidad del color (32, 24, 16 o 15 bits).
  - **Dispositivos y sonido**: portapapeles de texto bidireccional, solo de ida, solo de
    vuelta o desactivado; sonido en este Mac o sin sonido; micrófono del Mac; una carpeta
    del Mac como unidad en Windows; imprimir en la impresora predeterminada del Mac.
  - **Experiencia**: velocidad de la conexión (ajusta las casillas), fondo de escritorio,
    suavizado de fuentes, composición, arrastre con contenido, animaciones, estilos
    visuales, sombra del puntero y compresión.
  - **Teclado y ratón**: distribución del teclado de Windows e intercambiar botones.
  - **Sesión**: reconectar solo si se corta (Esc lo cancela).
- **VNC**: contraseña VNC, o usuario y contraseña de macOS para la «Compartición de pantalla»
  de otro Mac (autenticación ARD). Codificaciones Tight (JPEG), ZRLE, TRLE, CopyRect y Raw.
  - **Pantalla**: ajustar a la ventana o tamaño real (la imagen se desplaza con el puntero),
    millones o miles de colores (16 bits, más rápido) y dibujar el puntero aquí, sin retraso.
  - **Control**: solo ver, portapapeles (en los dos sentidos, solo hacia el remoto, solo
    hacia el Mac o ninguno; lo copiado en el Mac pasa al hacer clic), enviar ⌘ como Ctrl
    para PC o Linux, compartir la sesión con otros visores y reconectar sola.
- Teclado: el texto (con tildes, ñ y teclas muertas) va como texto; las teclas especiales y
  ⌃+tecla como teclas. ⌘V pega el portapapeles en el remoto; **⇧⌘V** teclea siempre el
  portapapeles carácter a carácter (cancelable con **Esc**); **⌥ + arrastrar** o **⇧⌘C**
  copia texto de la pantalla mediante **OCR nativo (Apple Vision)**; el resto de atajos con ⌘
  siguen siendo de Rusty. Una barra flotante discreta en la esquina superior derecha ofrece
  acceso rápido a **Pegar**, **Copiar texto** y **Ctrl+Alt+Del**.
- La contraseña se puede guardar en el Llavero.

### Proxmox VE (`Servidor / Clúster`, `Máquina`, `noVNC` y `termproxy`)

Perfiles de tipo **Proxmox** con conexión directa a la API HTTPS de Proxmox VE (puerto `8006`),
compatibles con gateways (VPN, salto SSH, proxy), en **dos modos**:

- **Modo Servidor / Clúster**:
  - Detecta automáticamente si el destino es un **servidor único** o un **clúster multinodo**
    (mostrando nombre del clúster, quórum, estado por nodo y guardando los demás nodos como
    respaldo automático en caso de caída).
  - Abre una **pestaña Dashboard interactiva** que separa las máquinas **encendidas** (listas
    para conectar en 1 clic, con soporte para abrir en panel dividido con `⌥+clic`) de las
    **apagadas**, permitiendo **Encender**, **Encender y conectar** (espera al arranque y abre
    la consola sola), **Reiniciar**, **Apagar (ACPI)**, abrir el **Shell del nodo** o guardar
    cualquier máquina como perfil vinculado (**+ Perfil**).
- **Modo Máquina específica**:
  - Puedes vincularla a un perfil **Servidor / Clúster** ya guardado (heredando host, puerto,
    token del Llavero, nodos de respaldo y gateway sin duplicar credenciales) o introducir
    datos directos.
  - Botón **Detectar VMs compatibles…**: consulta el servidor/clúster e inspecciona cada
    máquina para mostrar solo las configuraciones compatibles junto con su formato de vídeo
    detectado (las plantillas o VMs con `vga: none` sin `serial0` quedan filtradas con un
    selector opcional para inspeccionar el motivo).
  - **Migración HA y arranque automático**: si una VM migró a otro nodo del clúster, Rusty
    localiza el nodo actual automáticamente; si está apagada, pregunta para encenderla (o la
    enciende sola con la opción *«Encender automáticamente si está apagada»*).
- **Autodetección automática de vídeo y consola (`Auto`)**:
  - Inspecciona `vga`, `serial0` y `cmode` de cada máquina y elige automáticamente **noVNC**
    (gráfico, incluyendo `std`/`virtio`/`vmware`/`qxl`) o **Terminal nativo (`termproxy`)**
    (para `vga: serial0`, `vga: none + serial0`, contenedores LXC y shell de nodo). En VMs
    híbridas (`vga` + `serial0`) ofrece ambos modos con cambio rápido.
  - En **noVNC**, resuelve el problema clásico de copiar y pegar mediante **pegado tecleado
    con cadencia** (**⌘V** / **⇧⌘V**, que funciona en BIOS, GRUB, TTY de Linux y pantallas de
    login sin agentes instalados, cancelable con **Esc**), portapapeles RFB cuando hay agente,
    y **copia de texto por OCR nativo de macOS Vision** (**⌥ + arrastrar** o **⇧⌘C**).
- **Autenticación y TLS (TOFU)**: **Token API** (`PVEAPIToken=usuario@realm!tokenid=secreto`,
  recomendado) o **Usuario y contraseña** con **2FA / TOTP** interactivo, guardando secretos en
  el Llavero de macOS y fijando certificados autofirmados por gateway en
  `~/.config/rusty/proxmox_known_hosts` antes de enviar credenciales.

### Zmodem

Si en el servidor ejecutas `sz archivo`, Rusty lo recibe en Descargas; con `rz`, te pide los
archivos y los envía. El progreso sale en el propio terminal; ⌃C cancela.

## SFTP

⇧⌘F o el botón «SFTP». El panel sigue a la pestaña activa y reutiliza su conexión SSH ya
autenticada (también tras reconectar); si la pestaña aún está conectando, espera.

- Abre en la carpeta del terminal si se conoce; **⌖** vuelve a ella, **⌂** a la de inicio.
  La ruta se puede escribir. **.\*** muestra ocultos.
- Clic selecciona; doble clic entra en la carpeta o descarga el archivo a Descargas
  («Mostrar» lo enseña en Finder). Clic derecho o **⋯**: editar en local, descargar
  (también carpetas), renombrar/mover, permisos, copiar ruta, borrar (carpetas incluidas).
- **Editar en local** abre el archivo con tu editor y lo sube cada vez que guardas.
- Botones de la cabecera: subir archivos, subir una carpeta, nueva carpeta y actualizar
  (pasa el ratón por encima para ver qué hace cada uno). También puedes arrastrar desde
  Finder.
- Las transferencias muestran velocidad y tiempo restante; **Limpiar** quita las terminadas.
- En la pestaña **Archivos** del perfil SSH: carpeta remota al abrir, carpeta para las
  descargas, mostrar ocultos, qué hacer si el archivo ya existe (preguntar, sobrescribir,
  saltar o solo si es más nuevo), conservar fecha y permisos, y cuántos archivos copiar a
  la vez dentro de una carpeta.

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
un servidor local y Serie contra un pseudoterminal. SSH, Telnet y VNC se prueban también a
través de un gateway SOCKS5 en localhost (el de RDP va en su test opcional). Tests opcionales contra un OpenSSH real:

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

## Licencia

Rusty se distribuye bajo la [Licencia Apache 2.0](LICENSE).

`Rusty.app` incluye en `Contents/Resources/licenses/` los avisos de licencia de terceros:
los crates enlazados en el binario (`THIRD_PARTY_LICENSES.txt`, generado por
`scripts/third-party-licenses.py`) y los componentes de la micro-VM de los gateways. Esta
lleva el kernel Linux (GPL-2.0) y paquetes de Ubuntu con sus propias licencias (OpenVPN,
strongSwan, iproute2, BusyBox, glibc…); su código fuente completo se publica en cada
release como `Rusty-<versión>-vm-sources.tar`, y la imagen se compila desde
[`vm/image/`](vm/image/).
