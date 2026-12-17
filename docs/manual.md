# Manual de Cefiro Terminal

Todo lo que hace [Cefiro Terminal](../README.md), función por función: terminal nativa para macOS
escrita en Rust (gpui + libghostty-vt + russh), con perfiles Local, SSH, Telnet, Serie, RDP,
VNC, Proxmox VE y TrueNAS, carpetas, gateways y SFTP.

**Contenido:** [Instalar](#instalar) · [Actualizaciones](#actualizaciones) · [Atajos](#atajos) ·
[Pestañas, paneles y ventanas](#pestañas-paneles-y-ventanas) · [Ajustes](#ajustes-) ·
[Perfiles y carpetas](#perfiles-y-carpetas) · [Gateways](#gateways) · [SSH](#ssh) ·
[Escritorio remoto](#escritorio-remoto-rdp-y-vnc) · [Proxmox VE](#proxmox-ve-servidor--clúster-máquina-novnc-y-termproxy) ·
[TrueNAS](#truenas-servidor-máquina-vnc-y-consolas-de-texto) · [SFTP](#sftp) · [Tests](#tests) ·
[Licencia](#licencia)

## Instalar

Descarga `Cefiro-Terminal-<versión>-arm64.dmg` de la [última release](https://github.com/Cefiro-Labs/cefiro-terminal/releases/latest)
y arrastra Cefiro Terminal a Aplicaciones. Necesita macOS 13 o posterior en un Mac con Apple silicon.

La versión 0.4.0 se instala por separado de Rusty. Usa el identificador `io.cefiro.terminal`,
el servicio del Llavero `Cefiro Terminal` y la carpeta `~/.config/cefiro-terminal/`.
No importa ni borra las conexiones de Rusty. Registra tus perfiles en la nueva aplicación.
En scripts propios, cambia `TERM_PROGRAM=Rusty` por `TERM_PROGRAM=cefiro-terminal` y el prefijo
`RUSTY_` de las variables de desarrollo por `CEFIRO_TERMINAL_`.

Para compilarla tú: `scripts/bundle.sh` crea `dist/Cefiro Terminal.app` firmada ad hoc, y
`cargo run --release` la ejecuta en desarrollo.

## Actualizaciones

Cefiro Terminal se actualiza solo desde las [releases de GitHub](https://github.com/Cefiro-Labs/cefiro-terminal/releases):

- **Comprueba** si hay una versión nueva unos segundos después de abrirse y cada 6 horas (si
  falla, sin conexión o con GitHub limitando peticiones, lo reintenta a los 30 minutos), o
  cuando se pide con **Ajustes › Actualizaciones › Comprobar ahora**, que muestra el resultado
  en esa misma página, o con **Cefiro Terminal › Buscar actualizaciones…**, que abre esa página y pulsa
  **Comprobar ahora** (si hay abierto un editor —perfil, carpeta, gateway…—, Ajustes se abre al
  cerrarlo). Solo se ofrecen versiones con imagen para la
  arquitectura del Mac (`Cefiro-Terminal-<versión>-arm64.dmg` en Apple Silicon); las preliminares (betas,
  RC), solo si se activan. Al desactivarlas con una preliminar en oferta, se retira (se detiene
  su descarga) y se vuelve a buscar.
- **La descarga** va a `$TMPDIR/cefiro-terminal-update/`, una carpeta temporal privada del usuario. Empieza
  sola en segundo plano solo con **Buscar** y **Descargar actualizaciones automáticamente**
  activados y en una copia firmada con un Developer ID; si no, con **Descargar** en la hoja. Se puede cancelar, se reanuda donde se quedó
  si se corta la conexión y se detiene al salir de Cefiro Terminal. Una compilación de desarrollo
  (`cargo run`) avisa de las versiones nuevas pero nunca las descarga.
- **Se verifica antes de instalar**: tamaño y SHA-256 del `.dmg` frente al resumen que publica
  GitHub y/o al archivo `.sha256` de la release (al menos uno; si están los dos, deben
  coincidir). La `Cefiro Terminal.app` que sale de la imagen debe pasar `codesign --verify --deep
  --strict`, ser Cefiro Terminal (identificador, versión y ejecutable) y tener el entitlement de
  virtualización que necesita la VM de gateways. Si la instalada está firmada con un Developer
  ID, la nueva debe cumplir además un requisito de firma anclado en la CA de Apple con el mismo
  Team ID (una firma ad hoc puede declarar cualquier Team ID, así que no cuenta). Una copia
  firmada ad hoc (la de `scripts/bundle.sh`, o una release compilada sin los secretos de Apple)
  no tiene con qué comprobar quién hizo la actualización: confía solo en la release de GitHub
  (los dos resúmenes vienen de ella).
- Con una versión nueva, la barra superior muestra el botón **Actualizar** (con el porcentaje
  mientras se descarga, **Verificando…** mientras se comprueba, **Reiniciar para actualizar**
  cuando está lista e **Instalando…** al instalarla; tras un fallo, un icono de alerta con el
  motivo al pasar el puntero). Si no cabe sin estrechar la pestaña activa, solo muestra el
  icono. Abre la hoja **Actualización de software**: versión nueva y actual, fecha, tamaño,
  notas de la versión, progreso y los botones **Ver en GitHub**, **Más tarde**, **Descargar**,
  **Cancelar la descarga** o **Reiniciar para actualizar**. Cerrar la hoja (Más tarde, Esc o
  ×) no detiene nada, ni la descarga ni la instalación; los botones que empiezan una tarea
  esperan, desactivados, a que acabe la que esté en marcha.
- **Reiniciar para actualizar** pregunta antes, como al salir, si hay programas o conexiones
  abiertas o túneles VPN activos (salvo con «Confirmar antes de cerrar» desactivado).
  Comprueba que la app que se va a sustituir sigue siendo la versión en marcha y que la nueva
  es más reciente, y vuelve a verificar la copia junto a la app. Después cambia `Cefiro Terminal.app` por
  la nueva de una vez (`renamex_np` con `RENAME_SWAP`, sin sobrescribir nada de la app en
  marcha) y solo entonces detiene la VM de gateways (se cortan sus túneles; la versión nueva
  arranca la suya al conectar): si macOS no deja sustituir la app, los túneles siguen, y si la
  VM no se detiene, vuelve a poner la app anterior. Por último guarda la sesión y vuelve a abrir
  Cefiro Terminal con sus ventanas y pestañas, aunque «Restaurar sesión anterior» esté desactivado. Si algo falla, la app instalada no
  cambia y la hoja vuelve a abrirse para decir por qué, con **Reintentar** y **Mostrar el DMG
  en el Finder** para instalarla a mano. Si la versión nueva ya está instalada pero Cefiro Terminal no
  consigue volver a abrirse, la hoja lo dice y ofrece **Salir de Cefiro Terminal**: al abrirlo de nuevo
  se restauran sus ventanas y pestañas.
- **Cuándo no puede instalarse sola**: si Cefiro Terminal se ejecuta desde el propio DMG o desde una
  carpeta sin permiso de escritura (en Aplicaciones, cuando hace falta una cuenta de
  administrador), si macOS la ha trasladado a una ubicación temporal (*App Translocation*, al
  abrirla con cuarentena sin moverla a Aplicaciones) o en una compilación de desarrollo
  (`cargo run`). La hoja lo explica y ofrece **Descargar de GitHub** para instalarla a mano. Si
  macOS impide sustituir la app, indica dónde permitirlo (Ajustes del Sistema › Privacidad y
  seguridad › Gestión de apps).
- **Ajustes › Actualizaciones**: estado y última comprobación, **Comprobar ahora**, **Ver la
  actualización…** y los interruptores **Buscar actualizaciones automáticamente**, **Descargar
  actualizaciones automáticamente** (solo con la búsqueda automática activada) e **Incluir
  versiones preliminares** (`check_updates`, `download_updates` y `update_prereleases` en
  `settings.toml`).
- **Privacidad**: solo se contacta con GitHub (la API de releases y sus descargas), por HTTPS
  con `/usr/bin/curl` (sin leer su configuración ni otras CA) y un User-Agent genérico
  (`Cefiro Terminal/<versión>`), sin datos del usuario.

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
| ⌘I | Detalles de la sesión del panel activo (en un escritorio remoto que envía ⌘ como Ctrl, llega al remoto como Ctrl+I) |
| ⇧⌘F | Panel SFTP de la pestaña SSH activa |
| ⌘F | Buscar en el terminal (↑/Intro = más antiguo, ↓ = más reciente, Esc cierra) |
| ⌘↑ / ⌘↓ | Saltar al prompt anterior / siguiente (OSC 133) |
| ⇧⌘O | Seleccionar la salida del último comando (o clic derecho sobre una salida) |
| ⌘+ / ⌘- / ⌘0 | Aumentar / reducir / restablecer el tamaño de letra del panel |
| ⇧⌘L | Activar / desactivar el modo solo lectura del panel; en un escritorio remoto, alternar Control remoto / Solo ver |
| ⌘, | Ajustes |
| ⌘M / ⌘H / ⌥⌘H | Minimizar / ocultar Cefiro Terminal / ocultar las demás apps |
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
- Si hay muchas pestañas, primero se estrechan las demás y después la barra se desplaza; la
  activa no se estrecha (hasta 200 pt, o lo que quepa si la ventana es muy estrecha) y siempre
  queda a la vista, también al estrechar la ventana. Un punto ámbar en el icono indica que la
  conexión se está estableciendo, y una **!** roja que se ha caído o que falla su gateway (en
  cualquier panel de la pestaña, también en segundo plano). El tooltip de la pestaña muestra
  el destino, la ruta de gateways y el número de paneles.
- **Barra superior**: la zona de los semáforos mide lo mismo que la barra lateral y lleva el
  botón que la muestra u oculta (⌘B). A la derecha: **SFTP** (solo en pestañas SSH, ⇧⌘F), el
  botón de **dividir** (dividir a la derecha o abajo, maximizar, igualar, panel anterior o
  siguiente, cerrar panel) y **⋯** con las acciones del panel activo: **Detalles de la
  sesión…**, modo solo lectura (o **Solo ver** / **Control remoto** en un escritorio remoto),
  **Editar conexión…** (si el perfil del panel sigue guardado), **Redirecciones de
  puertos…** (SSH), **Pegado seguro…** y **Ajustes…**. El engranaje de Ajustes solo aparece
  aquí con la barra lateral oculta.
- **Barra de estado** bajo los paneles (**Ver › Barra de estado** o Ajustes › Apariencia la
  muestran u ocultan en todas las ventanas). Sigue al panel con foco: el estado (Local,
  Conectado, Conectando…, Sin conexión o Finalizada; clic abre los detalles de la sesión), el
  tipo y la dirección, la ruta de gateways (roja si uno falla o ya no existe, ámbar mientras
  su VPN conecta; clic abre un menú para editar el gateway, conectar, reconectar o desconectar
  la VPN y ver sus registros), la carpeta actual y el candado de solo lectura (clic lo
  alterna).
- Arrastra el separador entre paneles para cambiar su tamaño, o haz doble clic (o **⌥⌘=**)
  para igualar las divisiones. **⇧⌘↵** maximiza temporalmente el panel activo. Los paneles sin
  foco se atenúan un poco (se desactiva en Ajustes → Apariencia).
- En una pestaña dividida, cada panel tiene una fila de título con su icono, nombre, carpeta
  (shell local) o dirección, un punto si conecta o se ha caído, un candado si está en solo
  lectura y **×** para cerrarlo; el panel con foco lleva una franja de color. Clic en la fila
  enfoca el panel y doble clic lo maximiza.
- **Detalles de la sesión** (**⌘I** —salvo en un escritorio remoto con «⌘ como Ctrl», donde
  llega al remoto como Ctrl+I—, Ver › Detalles de la sesión…, **⋯** o clic en el estado de la
  barra de estado): nombre, tipo y dirección (con **Copiar dirección**), la ruta «Este
  Mac → gateways → destino», el estado de la conexión, la entrada (escritura, solo lectura o
  solo ver), el directorio y el perfil, con botones para editar la conexión o el gateway.
- Sin pestañas, la ventana muestra la bienvenida: **Nueva terminal local** (⌘T), **Buscar o
  conectar…** (⌘P), **Nueva conexión…** y **Ajustes…** (⌘,); debajo, más discretos, hasta 4
  conexiones guardadas, los terminales locales (o los shells detectados), **Nueva carpeta…** y
  el tema actual.
- **Modo solo lectura** (**⇧⌘L**, menú **⋯**, menú contextual o el candado de la barra de
  estado): bloquea teclado, pegado y clics al PTY mientras sigues pudiendo seleccionar, copiar,
  buscar y hacer scroll. Si intentas pegar, un aviso breve lo explica («Solo lectura: pegado
  bloqueado»). Con la barra de estado oculta, el panel muestra una píldora «Solo lectura».
- **Pegado seguro**: antes de pegar varias líneas, comandos con salto de línea sin *bracketed
  paste* o texto con secuencias de escape peligrosas (`\e[201~`), Cefiro Terminal muestra una vista previa
  con el destino (el panel y su dirección, con la ruta de gateways, o «Este Mac» y el shell) y
  el número de líneas, para confirmar (**Intro**) o cancelar (**Esc**). **⋯ › Pegado seguro…**
  pega pasando siempre por esa vista previa.
- **Progreso y notificaciones**: las barras de progreso OSC 9;4 aparecen en el panel y en su
  pestaña, y las notificaciones OSC 9 / 777 se muestran como notificaciones nativas de macOS.
- El historial en reposo se comprime automáticamente en segundo plano con LZ4.
- La barra lateral y el panel SFTP se redimensionan arrastrando su borde.
- Clic derecho en el terminal: si hay texto seleccionado lo copia (y limpia la selección); si
  no, pega. **⇧ + clic derecho** o **⌘ + clic derecho** abre siempre el menú contextual (copiar,
  pegar, buscar, dividir, SFTP, editar la conexión, limpiar, cerrar); también puede ponerse el
  menú como acción por defecto en Ajustes → Comportamiento.
- **Integración automática de shell** (`zsh`, `bash` y `fish`, activada por defecto en
  Ajustes → Comportamiento): inyecta seguimiento de carpeta OSC 7 y marcas de prompt OSC 133
  sin modificar `~/.zshrc` ni `~/.bashrc`. Permite saltar entre prompts (**⌘↑** / **⌘↓**),
  seleccionar la salida de un comando (**⇧⌘O** o clic derecho) y recibir una notificación
  nativa de macOS al terminar comandos largos en pestañas sin foco.
- **Entrada segura automática**: al escribir contraseñas en un PTY local (`sudo`, `ssh`,
  `passwd`…) o en los prompts de Cefiro Terminal (SSH, VNC, RDP, VPN), se activa automáticamente el
  *Secure Keyboard Input* de macOS (`EnableSecureEventInput`) y se libera al salir o perder foco.
  Mientras está activa, el panel muestra la píldora «Entrada segura».
- Al reabrir Cefiro Terminal vuelven las ventanas (con su posición y tamaño), pestañas, divisiones y
  **el contenido de la pantalla e historial** (snapshots binarios de `libghostty-vt` en
  `~/.config/cefiro-terminal/snapshots/`, los shells locales en su carpeta y las SSH reconectadas). Se
  desactiva en Ajustes.
- Si una conexión SSH, Telnet, serie, RDP, VNC, Proxmox o TrueNAS se cae (o no llega a conectar), el
  panel no se cierra: una banda al pie explica el motivo y la ruta de gateways, y avisa si la
  causa es que su VPN está caída o que el gateway ya no existe. **Reconectar** y **Cerrar**
  funcionan también en modo solo lectura; con el teclado, **R** o **Intro** reconecta y **Esc**
  cierra el panel (las demás teclas se ignoran). Durante la reconexión automática la banda
  ofrece **Cancelar**, y en un puerto serie que espera a que vuelva el dispositivo, **Dejar de
  esperar**. Mientras está caída no se pega nada («Sin conexión: pegado bloqueado») y el menú
  contextual ofrece **Reconectar**.
- Antes de cerrar un panel, pestaña o ventana, o de salir, Cefiro Terminal pregunta si hay un programa
  en marcha en un shell local o una conexión abierta. Se desactiva en Ajustes → Comportamiento.

## Ajustes (⌘,)

34 temas: 14 de color fijo (Cefiro Terminal, Obsidian, Catppuccin Mocha/Latte, Dracula, Nord,
Gruvbox, Solarized, One Dark, Tokyo Night…) y 20 con fondo de gradiente animado, con modo
automático **Claro/Oscuro siguiendo macOS** (eligiendo un tema distinto para cada modo).
Además: **contraste mínimo WCAG** (3:1, AA 4.5:1, AAA 7:1), fuente, tamaño, interlineado,
cursor, opacidad con desenfoque, copiar al seleccionar, **ocultar puntero al escribir**,
clic derecho, reabrir sesión con historial, historial, integración automática de shell,
avisos tras comandos largos, confirmar antes de cerrar y **Option como tecla Meta** (⌥B,
⌥F… envían Esc + tecla, útil en bash, zsh y emacs). Se aplican al momento y se guardan en
`~/.config/cefiro-terminal/settings.toml`.

Apariencia y Tipografía comparten una vista previa del terminal, siempre visible sobre la
página: el tema que eliges (con su gradiente; en modo automático, el del modo Claro u Oscuro
que estás editando), la fuente, el tamaño, el interlineado, el grosor, el cursor y el
contraste mínimo. El contraste mínimo está en **Apariencia › Salida del terminal**, junto a un
recordatorio de que cada conexión puede usar su propio tema, fuente y tamaño en su sección
Terminal (y cuántas tienen tema propio). En **Apariencia › Ventana** están también **Mostrar la
barra de estado** y **Usar filas compactas en la barra lateral** (solo el nombre de cada
conexión; la búsqueda sigue mostrando la dirección).

**Actualizaciones**: página **Actualizaciones** (*Updates* con la interfaz en inglés); ver
[Actualizaciones](#actualizaciones).

**Idioma**: la interfaz está en inglés por defecto; en Ajustes › Behavior › Language se cambia
a español (los menús de la barra se actualizan en un par de segundos). Los mensajes de la VM de
gateways (sus registros, errores y estados de los túneles) siguen también el idioma elegido, sin
reiniciarla; lo que escriben otros programas (los clientes VPN y `gvproxy`, en el registro de la
red) sale tal cual, en inglés.

## Perfiles y carpetas

La barra lateral muestra tus perfiles en carpetas (que pueden anidarse) y, aparte, los
`Host` de `~/.ssh/config`.

- Arriba, el buscador (⌘P) filtra por nombre, dirección o carpeta. Los resultados muestran
  siempre la dirección y, tras ellos, **SSH · lo escrito** conecta directamente (Intro lo usa
  si no hay coincidencias; también se llega con ↓ o con un clic).
- La lista tiene dos secciones: **En este Mac** (terminales locales; clic abre una pestaña) y
  **Conexiones** (carpetas, gateways y perfiles). Arrastra conexiones, carpetas y gateways
  para moverlos. Lo plegado se recuerda.
- Abajo, **Nueva conexión** crea un perfil en la carpeta o el gateway seleccionado (o en el que
  contiene la conexión seleccionada). Su flecha abre un menú con **Nueva conexión…**, **Nueva
  carpeta…** y **Nuevo gateway…** (en ese mismo sitio) y **Nueva terminal local…**. El
  engranaje abre Ajustes.
- Un punto marca los perfiles con sesión abierta en la ventana: verde si está conectada,
  ámbar mientras conecta y rojo, con la palabra «caída», si se ha caído. Una franja de color
  señala la del panel con foco. Clic derecho › **Ir a la sesión abierta** la muestra.
- Las filas son compactas (una línea; la dirección se ve al pasar el puntero). Desactívalo en
  Ajustes › Apariencia para ver la dirección bajo el nombre.
- Clic derecho en un perfil: conectar, editar, duplicar, borrar. En una carpeta:
  nueva conexión, gateway o subcarpeta, renombrar, borrar (su contenido pasa a la carpeta
  superior).
  En un host de `~/.ssh/config`: **Guardar como conexión…**.
- Clic selecciona, doble clic (o Intro) abre una pestaña. ⌘P busca entre todos.
- En el editor de conexiones, el protocolo se elige junto al nombre, en **General**. A la
  izquierda solo aparecen las secciones que usa ese protocolo, cada una con un contador de los
  ajustes que no están por defecto. Bajo **Ubicación** se ve por dónde sale la conexión:
  directa desde este Mac, por su propio ProxyJump o proxy (SSH, en **Red**), o por la ruta de
  gateways que hereda de su carpeta (o del servidor Proxmox o TrueNAS vinculado).
- Si algo falla al guardar, el editor salta a su sección y al campo. El puerto va de 1 a
  65535. **Guardar y conectar** (**Guardar y abrir** en Local) guarda y abre la conexión.
- El editor avisa si cierras con cambios sin guardar (Cancelar, ×, Esc o ⌘W).

| Tipo | Campos |
|---|---|
| Local | shell, argumentos, carpeta inicial, variables de entorno; arranque en su sección |
| SSH | host (o alias de `~/.ssh/config`), puerto, usuario, autenticación, clave, ProxyJump, guardar contraseña |
| Telnet | host, puerto |
| Serie | dispositivo (`/dev/cu.*`, detectados automáticamente), baudios; puerto y texto en sus secciones |
| VNC / RDP | host, puerto, usuario, dominio (RDP), guardar contraseña; pantalla y control en sus secciones |
| Proxmox VE | host, puerto (`8006`), token API o usuario+contraseña (2FA), nodo, recurso (QEMU/LXC/Nodo), VMID, consola (`noVNC` o `Terminal`) y botón **Detectar VMs compatibles…** |
| TrueNAS | modo (Servidor o Máquina), servidor vinculado, host, puerto (`443`), clave API o usuario+contraseña (2FA), destino (VM, contenedor, app o shell del sistema) con su nombre (y el contenedor de una app), consola de la VM (`Auto`, `VNC` o `Serie`), arranque automático y botón **Elegir del servidor…** |

Se guardan en `~/.config/cefiro-terminal/profiles.toml`; los hosts del antiguo `config.toml` se
importan la primera vez.

### Gateways

Un gateway es el sitio por el que salen las conexiones de un perfil en vez de salir del
Mac: un proxy **SOCKS5** o **HTTP CONNECT** (`[usuario:clave@]host:puerto`), un
**comando** que conecta su entrada y salida con el destino (`%h %p %r`, como
`ProxyCommand`) o un **salto SSH** (alias de `~/.ssh/config`, `usuario@host[:puerto]` o una
cadena `a,b`, como `ssh -J`). Sirve para SSH (también para el primer salto de ProxyJump y
para SFTP), Telnet, VNC, RDP, Proxmox VE y TrueNAS.

- Un gateway es una carpeta más del árbol: **todo lo que cuelga de él sale por él**, sin
  elegir nada en el editor de la conexión. Clic derecho en un gateway › **Nueva conexión
  aquí…**, **Nuevo gateway aquí…** o **Nueva carpeta aquí…**, o arrastra cosas encima.
  Las carpetas que hay dentro de un gateway también salen por él.
- **Nuevo gateway…** en el menú del botón **Nueva conexión** (abajo en la barra lateral), o
  clic derecho › **Nuevo gateway…**. El editor tiene, como el de perfiles, sus páginas a la
  izquierda. En **General** se elige el tipo, **VPN** o **Salto** (proxy, comando o salto
  SSH), y su cliente. Su apartado **Ruta** muestra dónde cuelga, la cadena completa por la que
  sale (Este Mac → gateways de fuera → este gateway), cuántas conexiones salen por él (con sus
  nombres) y, si no puede colgar ahí, por qué.
- **Gateways anidados**: un gateway dentro de otro sale por él. Por ejemplo, un salto SSH
  dentro de una VPN, o un proxy al que solo se llega desde una máquina de salto. Un gateway
  de tipo comando no puede ir dentro de otro (corre en el Mac), y una VPN tampoco, de
  momento: la VPN arranca en la micro-VM y aún no sabe salir por otro gateway.
- Dentro de un gateway solo hay conexiones remotas: la terminal local y el puerto serie no
  aparecen al crear una conexión ahí, ni se pueden arrastrar dentro.
- La barra de estado muestra la ruta de gateways del panel activo (p. ej. `VPN oficina →
  Bastión`), y el tooltip de la pestaña también. Si un gateway ha desaparecido o su VPN se
  cae, la pestaña muestra una **!** roja.
- El nombre del servidor se resuelve en el gateway, nunca con el DNS del Mac.
- Una conexión cuyo gateway se ha borrado a mano en `profiles.toml` no conecta en directo:
  da error hasta que la mueves. Borrar un gateway desde la barra lateral sube un nivel lo
  que contenía, que deja de salir por él.
- Las versiones anteriores elegían el gateway en el perfil o en la carpeta. Al abrir
  `profiles.toml`, cada elección se convierte en su sitio en el árbol: la carpeta o el
  perfil pasa a colgar de ese gateway, y el gateway ocupa el lugar del primero que se mueve.
- Las claves de los servidores alcanzados por un gateway se guardan aparte, porque la misma
  dirección puede ser otra máquina en la red de cada gateway: SSH en
  `~/.config/cefiro-terminal/known_hosts.d/<id>`, y RDP, Proxmox y TrueNAS en `rdp_known_hosts`,
  `proxmox_known_hosts` y `truenas_known_hosts` con el prefijo `gw/<id>/`. La primera conexión por un gateway vuelve a preguntar por la huella aunque el
  servidor ya estuviera en `~/.ssh/known_hosts`. Las CA (`@cert-authority`) y las claves
  revocadas de `~/.ssh/known_hosts` siguen valiendo.
- Si el perfil SSH tiene además su propio proxy o `ProxyCommand`, manda el gateway.
- VNC no cifra: desde el gateway hasta el servidor el tráfico va en claro.

#### Gateways VPN

Un gateway también puede ser una **VPN** (WireGuard, OpenVPN, Cisco AnyConnect,
GlobalProtect, Ivanti/Pulse, Fortinet, F5, Array o IPsec IKEv2/IKEv1) que Cefiro Terminal conecta dentro
de una pequeña máquina virtual Linux propia (Virtualization.framework, solo Mac con Apple
silicon). Así puedes tener a la vez las VPN de varios clientes, aunque usen las mismas
subredes, y ninguna toca la red del Mac: ni rutas, ni DNS, ni interfaces nuevas.

El editor de cada VPN tiene sus páginas a la izquierda, como el de perfiles, y su barra de
título muestra el cliente y el estado del túnel. **General** tiene el nombre, el tipo y el
cliente, la desconexión por inactividad, el color y la ubicación con su ruta; el resto son las
páginas de cada tipo, con lo que permite el cliente oficial:

- *WireGuard* (como la app oficial): **Interfaz** con clave privada (**Generar** crea un
  par nuevo y se muestra la clave pública para copiarla), direcciones, DNS, MTU y puerto;
  **Pares** con clave pública, IP permitidas, endpoint, clave precompartida y keepalive,
  para añadir o quitar. **Importar archivo…** (un `.conf`) o **Pegar** rellena los campos;
  se guarda lo que ves.
- *OpenVPN* (como OpenVPN Connect): **Perfil** con el `.ovpn` importado o pegado (los
  archivos que menciona, `ca`, `cert`, `key`, `tls-auth`…, se incorporan; **Descartar la
  importación** deja el que ya estaba guardado, y el usuario y la contraseña de antes si el
  `.ovpn` traía los suyos), usuario, contraseña y la contraseña de la
  clave privada si está cifrada. **Conexión** sustituye
  el servidor y el protocolo (UDP/TCP) del perfil, el tiempo de espera, el MTU o ignora el
  IPv6 del servidor. **Seguridad**: TLS mínimo, cifrados antiguos (BF-CBC) y compresión.
- *Cisco · GlobalProtect · Ivanti…* (openconnect): **Servidor** con el protocolo (Cisco
  AnyConnect, GlobalProtect, Ivanti/Pulse, Juniper, Fortinet, F5 o Array), el grupo y el
  grupo de usuario (*portal* o *gateway* en GlobalProtect). **Autenticación**: usuario y
  contraseña o SAML, **token OTP** (con la semilla TOTP/HOTP, Cefiro Terminal genera los códigos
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
  Al conectar, Cefiro Terminal abre la página de inicio de sesión en tu navegador y, al terminar,
  recoge la sesión y conecta la VPN dentro de la VM; tienes 3 minutos. El FortiGate debe
  redirigir a `127.0.0.1:8020` (su `saml-redirect-port` por defecto) y el Cisco ASA o FTD
  debe tener `saml external-browser` en el grupo. Los puertos 8020 y
  29786 del Mac deben estar libres mientras inicias sesión.
- *IPsec* (strongSwan): **IKEv2** como la VPN IKEv2 de macOS (usuario y contraseña EAP,
  certificado `.p12` o clave compartida) o **IKEv1 · Cisco IPSec** (nombre de grupo, clave
  del grupo, usuario y contraseña XAuth, para ASA, Meraki y muchos firewalls). Identidad
  del servidor y local, CA propia o las del sistema y, en **Avanzado**, propuestas IKE y
  ESP, intervalo DPD, MOBIKE y las redes que van por el túnel (vacío: todo).
- **Registros** (en una VPN ya guardada): el estado del túnel, con el motivo si se ha caído, y
  lo que registra su cliente en la VM, actualizado cada dos segundos, con **Copiar** y
  **Todos los registros de la VM…** (disponible cuando no hay cambios sin guardar).
- **Certificado electrónico**: en *Cisco · GlobalProtect · Ivanti…* (todos sus
  protocolos), *FortiGate*, *IPsec* y *OpenVPN*, **Elegir del Llavero…** lista los
  certificados con clave privada instalados en el Mac (FNMT, el de la empresa…) y usa el
  que elijas; también se puede importar un archivo (`.p12`, `.pfx` o `.pem`). macOS pide
  permiso para exportarlo una vez: Cefiro Terminal lo guarda en su entrada del Llavero, porque la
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
  muestra el progreso. La barra lateral lo indica con un punto (verde *conectada*, ámbar
  *conectando*, rojo *caída*). Si el túnel cae, la ruta de la barra de estado se pone roja y
  la pestaña muestra una **!**. Clic derecho en la barra lateral, o clic en la ruta de la
  barra de estado: **Conectar la VPN** / **Reconectar la VPN**, **Desconectar la VPN** y
  **Registros…**.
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
  en marcha al cerrar Cefiro Terminal mientras haya VPN conectadas; sin ellas se apaga sola a los
  diez minutos. **Ajustes › Gateways VPN** muestra su estado, permite reiniciarla (así
  toma los procesadores y la memoria nuevos; los gateways que estaban conectados se vuelven a
  conectar solos y, si alguno pide un código o una aprobación, se abre su pestaña para
  responder) o apagarla, ver los registros (uno por cada
  túnel de la VM, con su estado, además de los de la VM, la consola y la red) y cambiar
  procesadores y memoria. Mientras está en marcha, **Monitorización** dibuja en dos
  gráficas en tiempo real (el último minuto, una muestra por segundo) el uso de CPU y de
  memoria dentro de la VM. Los registros de una VPN concreta se abren también desde su menú
  contextual o en la página Registros de su editor.
- La primera vez Cefiro Terminal descarga la imagen de la VM (unos 39 MB) de las *releases* del
  repositorio y comprueba su SHA-256. Mientras el repositorio sea privado necesita un
  token: el de `gh auth login` o la variable `GITHUB_TOKEN`. También necesita `gvproxy`,
  que ya trae podman (`brew install podman`).
- Al ejecutar con `cargo run`, la primera vez Cefiro Terminal se copia a
  `~/Library/Application Support/Cefiro Terminal/bin/cefiro-terminal-vmd` y se firma con el permiso de
  virtualización; `scripts/bundle.sh` firma la app con ese permiso directamente.
- Registros, sockets e imágenes: `~/Library/Application Support/Cefiro Terminal/vm/`.

### Local

- **Arranque**: un comando que se escribe al abrir (`htop`, `tmux attach`…), shell de
  inicio de sesión o no (`-l`), abrir en la carpeta de la pestaña actual y qué hacer al
  terminar la shell: cerrar, cerrar solo si no hubo error o dejarla abierta para leer el
  último mensaje (Intro o Esc la cierra).

### Sección Terminal (Local, SSH, Telnet y serie)

- **Tema** propio del perfil (por ejemplo, uno rojizo para producción), **fuente** y
  **tamaño de letra**.
- **Palabras resaltadas** en toda la salida (`error, warning…`, sin importar mayúsculas).
- **Campana**: nada, sonido o destello.
- **Historial** propio (líneas guardadas por encima de la pantalla).
- Borrar envía **^H** en vez de DEL, para equipos antiguos.
- **Registro**: guarda lo que se ve en un archivo de texto sin colores, uno por pestaña,
  en `~/Documents/Cefiro Terminal/Registros` o la carpeta que elijas.

### SSH

Autenticación «Automático»: ssh-agent → claves (pide frase de paso) → keyboard-interactive →
contraseña. También se puede fijar a un solo método. Con «Guardar la contraseña en el
Llavero» la contraseña se guarda en el Llavero de macOS (servicio «Cefiro Terminal») tras el primer
acceso correcto, y se borra sola si deja de funcionar. Las huellas de host se verifican
contra `~/.ssh/known_hosts`.

- **Certificados de host**: si `known_hosts` tiene una línea `@cert-authority` que cubre el
  host, Cefiro Terminal pide el certificado y lo acepta sin preguntar cuando lo firma esa CA, está en
  vigor y es para ese nombre. Si no, vuelve a la clave normal (y pregunta como siempre).
- **Redirecciones de puertos** en el perfil o en vivo (clic derecho en el terminal o **⋯** →
  «Redirecciones de puertos…»):
  - Local `8080:db.interna:5432` (como `ssh -L`)
  - Remota `9000:localhost:3000` (como `ssh -R`)
  - SOCKS `1080` (como `ssh -D`; SOCKS4/4a/5)

  Se rearrancan al reconectar. También se leen `LocalForward`, `RemoteForward` y
  `DynamicForward` de `~/.ssh/config`. En el diálogo en vivo cada redirección indica si está
  **Guardada** (viene del perfil o de `~/.ssh/config` y la arrancan todas sus pestañas) o es
  **Solo esta pestaña** (añadida en vivo; desaparece al cerrarla), su estado (activa,
  arrancando, al conectar) y, si falla, el error justo debajo.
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

En cualquier perfil: pares «espera → escribe». Cefiro Terminal mira la salida (sin colores) y cuando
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
  del servidor y la recuerda en `~/.config/cefiro-terminal/rdp_known_hosts`. En sus secciones del
  perfil (cada una con **Restablecer esta sección**):
  - **Pantalla**: resolución ajustada a la ventana (y que la sigue al redimensionar) o fija
    (1280×720 … 3840×2160, o personalizada), optimizar para Retina, escala de Windows
    (automática o 100–300 %) y calidad del color (32, 24, 16 o 15 bits).
  - **Dispositivos**: portapapeles de texto bidireccional, solo de ida, solo de
    vuelta o desactivado; sonido en este Mac o sin sonido; micrófono del Mac; una carpeta
    del Mac como unidad en Windows; imprimir en la impresora predeterminada del Mac.
  - **Experiencia**: velocidad de la conexión (ajusta las casillas), fondo de escritorio,
    suavizado de fuentes, composición, arrastre con contenido, animaciones, estilos
    visuales, sombra del puntero y compresión.
  - **Teclado**: distribución del teclado de Windows, intercambiar botones del ratón
    y reconectar solo si se corta (Esc lo cancela).
- **VNC**: contraseña VNC, o usuario y contraseña de macOS para la «Compartición de pantalla»
  de otro Mac (autenticación ARD). Codificaciones Tight (JPEG), ZRLE, TRLE, CopyRect y Raw.
  - **Pantalla**: ajustar a la ventana o tamaño real (la imagen se desplaza con el puntero),
    millones o miles de colores (16 bits, más rápido) y dibujar el puntero aquí, sin retraso.
  - **Control**: solo ver (cómo empieza; ⇧⌘L lo cambia en caliente), portapapeles (en los
    dos sentidos, solo hacia el remoto, solo hacia el Mac o ninguno; lo copiado en el Mac
    pasa al hacer clic), enviar ⌘ como Ctrl para PC o Linux, compartir la sesión con otros
    visores y reconectar sola.
- Teclado: el texto (con tildes, ñ y teclas muertas) va como texto; las teclas especiales y
  ⌃+tecla como teclas. ⌘V pega el portapapeles en el remoto; **⇧⌘V** teclea siempre el
  portapapeles carácter a carácter (cancelable con **Esc**); **⌥ + arrastrar** o **⇧⌘C**
  copia texto de la pantalla mediante **OCR nativo (Apple Vision)**; el resto de atajos con ⌘
  siguen siendo de Cefiro Terminal. Una barra sobre la imagen (sin taparla) ofrece **Copiar texto**
  (OCR, ⇧⌘C), **Pegar** (⇧⌘V; mientras teclea pasa a **Detener pegado** y un aviso indica en
  qué escritorio está tecleando), **Ctrl+Alt+Supr** y, si el panel se abrió desde un perfil,
  un botón para editar la conexión (mientras el perfil siga guardado).
- **Control remoto / Solo ver**: **⇧⌘L**, el menú **⋯** o el candado de la barra de estado
  cambian en caliente entre controlar el escritorio y solo mirarlo, sin guardarlo en el
  perfil (la opción «Solo ver» del perfil VNC solo fija cómo empieza). En solo ver no llega al
  remoto nada del teclado, el ratón ni el portapapeles; Pegar y Ctrl+Alt+Supr se ocultan y el
  OCR sigue funcionando. Con la barra de estado oculta, el conmutador está en la barra del
  escritorio.
- La contraseña se puede guardar en el Llavero.

### Proxmox VE (`Servidor / Clúster`, `Máquina`, `noVNC` y `termproxy`)

Perfiles de tipo **Proxmox** con conexión directa a la API HTTPS de Proxmox VE (puerto `8006`),
compatibles con gateways (VPN, salto SSH, proxy), en **dos modos**:

- **Modo Servidor / Clúster**:
  - Detecta automáticamente si el destino es un **servidor único** o un **clúster multinodo**
    (mostrando nombre del clúster, quórum, estado por nodo y guardando los demás nodos como
    respaldo automático en caso de caída).
  - Abre una **pestaña Dashboard interactiva**. La cabecera resume el servidor o el clúster
    (nodos en línea, quórum y dirección) y ofrece **Shell del nodo** (`⌥+clic` lo abre en un
    panel dividido). Los filtros quedan fijos sobre la lista: **Todas / Encendidas /
    Apagadas** con contadores, nodos del clúster, **Incompatibles** y búsqueda por nombre,
    VMID, nodo o vídeo.
  - Cada máquina ocupa una fila con nombre, tipo · VMID, uso de CPU y memoria, nodo y estado,
    y muestra una sola acción: **Conectar · noVNC/Terminal** si está encendida (`⌥+clic` la
    abre en un panel dividido) o **Encender** / **Reanudar** si no. El botón **⋯** o el clic
    derecho abren el resto: **Encender y conectar** (espera al arranque y abre la consola
    sola), **Abrir en una división**, el otro modo de consola de las VMs híbridas, **Guardar
    como perfil** (perfil vinculado) y **Reiniciar…** / **Apagar…**, que piden confirmación
    indicando la máquina, su VMID y su nodo. Mientras una acción está en curso, la fila lo
    indica (Arrancando…, Apagando…, Reiniciando…).
- **Modo Máquina específica**:
  - Puedes vincularla a un perfil **Servidor / Clúster** ya guardado (heredando host, puerto,
    token del Llavero, nodos de respaldo y gateway sin duplicar credenciales) o introducir
    datos directos.
  - Botón **Detectar VMs compatibles…**: consulta el servidor/clúster e inspecciona cada
    máquina para mostrar solo las configuraciones compatibles junto con su formato de vídeo
    detectado (las plantillas o VMs con `vga: none` sin `serial0` quedan filtradas con un
    selector opcional para inspeccionar el motivo).
  - **Migración HA y arranque automático**: si una VM migró a otro nodo del clúster, Cefiro Terminal
    localiza el nodo actual automáticamente; si está apagada, pregunta para encenderla (o la
    enciende sola con la opción *«Encender automáticamente si está apagada»*).
- **Autodetección automática de vídeo y consola (`Auto`)**:
  - Inspecciona `vga`, `serial0` y `cmode` de cada máquina y elige automáticamente **noVNC**
    (gráfico, incluyendo `std`/`virtio`/`vmware`/`qxl`) o **Terminal nativo (`termproxy`)**
    (para `vga: serial0`, `vga: none + serial0`, contenedores LXC y shell de nodo). En VMs
    híbridas (`vga` + `serial0`) ofrece ambos modos (en el Dashboard, el otro está en el menú
    **⋯**).
  - En **noVNC**, resuelve el problema clásico de copiar y pegar mediante **pegado tecleado
    con cadencia** (**⌘V** / **⇧⌘V**, que funciona en BIOS, GRUB, TTY de Linux y pantallas de
    login sin agentes instalados, cancelable con **Esc**), portapapeles RFB cuando hay agente,
    y **copia de texto por OCR nativo de macOS Vision** (**⌥ + arrastrar** o **⇧⌘C**).
- **Autenticación y TLS (TOFU)**: **Token API** (`PVEAPIToken=usuario@realm!tokenid=secreto`,
  recomendado) o **Usuario y contraseña** con **2FA / TOTP** interactivo, guardando secretos en
  el Llavero de macOS y fijando certificados autofirmados por gateway en
  `~/.config/cefiro-terminal/proxmox_known_hosts` antes de enviar credenciales. Si el Dashboard pide el
  secreto, **Guardar en el Llavero de macOS** lo guarda en cuanto inicia sesión, y el perfil del
  servidor (y las máquinas vinculadas) lo usan desde entonces.

### TrueNAS (`Servidor`, `Máquina`, VNC y consolas de texto)

Perfiles de tipo **TrueNAS** que hablan con la API de TrueNAS por WebSocket sobre HTTPS
(puerto `443`): JSON-RPC en `/api/current` (25.04 y posteriores) o el protocolo anterior en
`/websocket` (24.10 y CORE), elegido solo. Admiten gateways (VPN, salto SSH, proxy) y tienen
**dos modos**:

- **Modo Servidor**: abre una **pestaña Dashboard**. La cabecera muestra el nombre del
  servidor, su versión, el tiempo encendido, núcleos y memoria, y ofrece **Shell del sistema**
  (`⌥+clic` lo abre en un panel dividido). Sobre la lista quedan fijos los filtros **Todas /
  Encendidas / Apagadas**, los de tipo (**VMs**, **Contenedores**, **Apps**, si hay más de
  uno) y la búsqueda por nombre, tipo o imagen.
  - Cada VM, contenedor o app ocupa una fila con nombre, consola detectada (`VNC · Serial`,
    `Serial`, `Shell`…), vCPU, memoria y estado, y una sola acción: **Conectar ·
    VNC/Serie/Shell** si está encendida (`⌥+clic` en una división) o **Encender** /
    **Reanudar** si no. **⋯** o el clic derecho abren el resto: **Abrir en una división**, la
    otra consola de una VM con VNC, un **Shell en** cada contenedor de una app con varios,
    **Abrir la pantalla en el navegador** para las VMs con SPICE (el cliente web de TrueNAS),
    **Encender y conectar**, **Guardar como perfil** (vinculado al servidor) y
    **Reiniciar…** / **Detener…**, con confirmación. Una app se «reinicia» volviendo a
    desplegarla.
- **Modo Máquina**: se conecta directamente a una **VM**, un **contenedor**, una **app** o el
  **shell del sistema**. Puede heredar host, credenciales del Llavero y gateway de un perfil
  **Servidor** ya guardado, o llevar los suyos. **Elegir del servidor…** lista lo que ejecuta
  el servidor y rellena el tipo y el nombre. Si la máquina está apagada, pregunta si
  encenderla (o la enciende sola con *«Encender automáticamente si está apagada»*).
- **Consolas**:
  - **VM**: en `Auto`, la pantalla **VNC** si la VM tiene una (TrueNAS 25.10 y posteriores;
    antes solo había SPICE) y si no, la **consola serie** (`virsh console`, sale con `Ctrl+]`).
    El VNC se abre con el visor de Cefiro Terminal (portapapeles, solo ver, OCR, pegado tecleado)
    directamente en el puerto que da TrueNAS; si la pantalla escucha solo en `127.0.0.1` (lo
    que TrueNAS pone por defecto), Cefiro Terminal lo explica y en `Auto` abre la consola serie. Si el
    usuario no puede ver la contraseña VNC, Cefiro Terminal la pide.
  - **Contenedores** (Incus en 25.04/25.10, LXC desde 27), **apps** (Docker; un contenedor
    concreto con *Contenedor (servicio)*, o el primero en marcha) y el **shell del sistema**:
    un terminal nativo por el shell web de TrueNAS (`/websocket/shell`), con token de un solo
    uso y el tamaño de la ventana sincronizado.
- **Autenticación y TLS (TOFU)**: **clave API** (con su usuario; Cefiro Terminal solo la envía por
  HTTPS, porque TrueNAS revoca las claves usadas sin cifrar) o **usuario y contraseña** con el
  **código de un solo uso (2FA)** pedido al conectar. El Dashboard necesita una clave API o un
  usuario sin 2FA. Los secretos van al Llavero y los certificados autofirmados se fijan por
  gateway en `~/.config/cefiro-terminal/truenas_known_hosts` antes de enviar credenciales. Si el
  Dashboard pide el secreto, **Guardar en el Llavero de macOS** lo guarda en cuanto inicia
  sesión, y el perfil del servidor (y las máquinas vinculadas) lo usan desde entonces. En
  TrueNAS 24.10 una sesión con clave API no puede abrir shells (usa contraseña).

### Zmodem

Si en el servidor ejecutas `sz archivo`, Cefiro Terminal lo recibe en Descargas; con `rz`, te pide los
archivos y los envía. El progreso sale en el propio terminal; ⌃C cancela.

## SFTP

⇧⌘F o el botón «SFTP» de la barra superior lo abren y lo cierran; la **×** de su cabecera
(«nombre · SFTP») también lo cierra. El panel sigue a la pestaña activa y reutiliza su
conexión SSH ya autenticada (también tras reconectar); si la pestaña aún está conectando,
espera.

- Abre en la carpeta del terminal si se conoce. Junto a la ruta, que se puede escribir:
  **←** carpeta superior, **⌂** carpeta de inicio y **⌖** la carpeta del terminal.
- **Subir** abre un selector que admite archivos y carpetas a la vez; también puedes
  arrastrarlos desde Finder. **Nueva carpeta** crea una. A la derecha, el **ojo** muestra u
  oculta los archivos ocultos y **↻** actualiza.
- Clic selecciona (un clic en el hueco de la lista quita la selección); doble clic entra en la
  carpeta o descarga el archivo a Descargas. Abajo, una barra actúa sobre lo seleccionado y
  queda atenuada si no hay nada: **Descargar** (o **Descargar carpeta**; descargar quita la
  selección), copiar la ruta (avisa con «Ruta copiada») y **⋯**, el mismo menú que el clic
  derecho: editar en local, descargar (también carpetas), renombrar/mover, permisos, copiar
  ruta y borrar (carpetas incluidas).
- **Editar en local** abre el archivo con tu editor y lo sube cada vez que guardas.
- Las transferencias quedan fijas al pie, con el host en su cabecera (al pasar el puntero por
  un nombre se ven el host y la ruta remota): porcentaje, velocidad, tiempo restante y **×**
  para cancelar. **Mostrar en el Finder** enseña una descarga terminada; **Borrar** quita las
  terminadas.
- Si una operación falla, el error queda en una barra bajo la lista hasta que la cierras o se
  vuelve a cargar la lista.
- En la sección **Archivos** del perfil SSH: carpeta remota al abrir, carpeta para las
  descargas, mostrar ocultos, qué hacer si el archivo ya existe (preguntar, sobrescribir,
  saltar o solo si es más nuevo), conservar fecha y permisos, y cuántos archivos copiar a
  la vez dentro de una carpeta.

Para que Cefiro Terminal sepa la carpeta del shell remoto, el título debe ser «user@host: ruta»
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
CEFIRO_TERMINAL_SSHD_PORT=2222 CEFIRO_TERMINAL_SSHD_KEY=~/.ssh/clave_de_prueba CEFIRO_TERMINAL_SSHD_CA=ca.pub cargo test real_openssh -- --ignored
```

(`CEFIRO_TERMINAL_SSHD_CA` es la CA que firmó el `HostCertificate` del servidor.) Y contra `rz`/`sz`
reales (`cargo install rzsz`):

```bash
CEFIRO_TERMINAL_RZSZ_BIN=~/.cargo/bin cargo test with_rzsz -- --ignored
```

VNC se prueba siempre contra `rustvncserver`. RDP, contra el servidor de IronRDP compilado
aparte (con NLA y un certificado autofirmado):

```bash
CEFIRO_TERMINAL_RDP_SERVER="ruta/al/servidor cert.pem key.pem" cargo test against_ironrdp_server -- --ignored
```

## Licencia

Cefiro Terminal se distribuye bajo la [Licencia Apache 2.0](../LICENSE).

`Cefiro Terminal.app` incluye en `Contents/Resources/licenses/` los avisos de licencia de terceros:
los crates enlazados en el binario (`THIRD_PARTY_LICENSES.txt`, generado por
`scripts/third-party-licenses.py`), los módulos Go de `gvproxy`
(`gvproxy/THIRD_PARTY_LICENSES.txt`, generado por `scripts/go-licenses.py` a partir del
propio binario) y los componentes de la micro-VM de los gateways. Esta
lleva el kernel Linux (GPL-2.0) y paquetes de Ubuntu con sus propias licencias (OpenVPN,
strongSwan, iproute2, BusyBox, glibc…); su código fuente completo se publica en cada
release como `Cefiro-Terminal-<versión>-vm-sources.tar`, y la imagen se compila desde
[`vm/image/`](../vm/image/).
