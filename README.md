<h1 align="center">
  <img src="assets/icon.svg" alt="Cangrejo de Rusty con el símbolo del terminal" width="128" height="128">
  <br>Rusty
</h1>
<p align="center">
  El terminal para macOS con el que administras todos tus equipos desde una sola ventana.
  <br />
  <a href="#acerca-de">Acerca de</a>
  ·
  <a href="https://github.com/Cefiro-Labs/Rusty/releases/latest">Descargar</a>
  ·
  <a href="docs/manual.md">Manual</a>
  ·
  <a href="#compilar">Compilar</a>
</p>

<p align="center">
  <img src="docs/images/rusty.png" alt="Rusty con una sesión SSH en web-01 a través de un bastión y la barra lateral de conexiones" width="900">
</p>

## Acerca de

Rusty es un terminal nativo para macOS escrito en Rust. Reúne el shell local, SSH, el
escritorio remoto y tus servidores Proxmox y TrueNAS en pestañas de la misma ventana, con
cada conexión guardada en tu barra lateral.

Cada conexión puede salir por un **gateway**: un proxy, un salto SSH o una **VPN que corre
aislada en una micro-VM** Linux. Puedes tener abiertas las VPN de varios clientes a la vez,
aunque compartan subredes, sin tocar la red del Mac.

## Qué incluye

|  |  |
|---|---|
| **Terminal** | Pestañas, divisiones y ventanas, 34 temas (20 con fondo animado), búsqueda, enlaces, imágenes Kitty e integración con zsh, bash y fish. |
| **SSH y SFTP** | Claves, agente, certificados, ProxyJump, redirecciones y X11, con un panel SFTP sobre la misma conexión. |
| **Escritorio remoto** | RDP y VNC en una pestaña más, con portapapeles y, en RDP, sonido y unidades compartidas. |
| **Proxmox VE y TrueNAS** | Un panel con tus máquinas virtuales y contenedores (y las apps de TrueNAS), con sus consolas y acciones de encendido. |
| **Gateways y VPN** | WireGuard, OpenVPN, AnyConnect, GlobalProtect, Fortinet, IPsec y más, cada una aislada en la micro-VM. |
| **Y además** | Telnet, puerto serie, Zmodem, scripts de inicio, contraseñas en el Llavero y actualizaciones automáticas. |

## Descargar

Descarga el `.dmg` de la [última versión](https://github.com/Cefiro-Labs/Rusty/releases/latest)
y arrastra Rusty a Aplicaciones. Funciona en macOS 13 o posterior con Apple silicon, y a
partir de ahí se actualiza solo.

## Manual

El [manual](docs/manual.md) explica cada función con detalle: atajos, perfiles y carpetas,
gateways y VPN, cada protocolo, SFTP y ajustes.

## Compilar

```bash
cargo run --release   # ejecutar
cargo test            # tests
scripts/bundle.sh     # crear dist/Rusty.app
```

La arquitectura y las convenciones del código están en [AGENTS.md](AGENTS.md); la micro-VM
de los gateways, en [vm/README.md](vm/README.md).

## Licencia

Rusty se distribuye bajo la [Licencia Apache 2.0](LICENSE). La micro-VM incluye software con
otras licencias (kernel Linux GPL-2.0 y paquetes de Ubuntu); su código fuente se publica en
cada release. Más detalles en el [manual](docs/manual.md#licencia).
