# VM de gateways (Fase 0: prototipo)

Micro-VM Linux que Cefiro Terminal arrancará con Virtualization.framework para conectar
varias VPN de clientes a la vez sin tocar la red del Mac. Cada gateway vive en
su propio *network namespace* dentro de la VM; la única salida del tráfico del
usuario es el túnel de su VPN (kill switch), y el Mac nunca ve rutas, DNS ni
interfaces de las VPN.

Este directorio es un workspace de Cargo aparte: `cargo build` en la raíz del
repositorio no lo compila.

```
vm/
├── agent/   cefiro-terminal-vm-agent: PID 1 de la VM (Linux, binario estático musl)
├── vmm/     cefiro-terminal-vmm: lanza la VM en macOS y expone el agente (vsock → Unix/SOCKS5)
└── image/   kernel, rootfs, QEMU y test e2e
```

## Cómo funciona

```
 Mac                                   VM (Linux arm64, ~1 s en arrancar)
 ───                                   ──────────────────────────────────
 Cefiro Terminal ──SOCKS5──► cefiro-terminal-vmm ──vsock──► cefiro-terminal-vm-agent
                       │                  │  connect{gw, host, port}
                       │                  ▼
                       │               netns rgw0 ── wg0 ══ túnel ══► red del cliente A
                       │               netns rgw1 ── tun0 ═ túnel ══► red del cliente B
                       │                  │ (solo el tráfico cifrado de la VPN sale)
                       ▼                  ▼
                   gvproxy ◄── eth0 (NAT 198.18.0.0/15) ── virtio-net
                 (sockets normales del usuario: el Mac no cambia sus rutas)
```

- **Gateway `i`** = namespace `rgw<i>` unido a la VM por un par veth
  (198.18.0.0 + 4i, /30). La VM hace NAT hacia `eth0`; los gateways no se ven
  entre sí ni ven los servicios de la VM.
- **Kill switch**: el agente crea las conexiones del usuario dentro del
  namespace con la marca `0x1`; una regla nftables rechaza todo paquete marcado
  que intente salir por `eth0`. Si el túnel cae, la conexión falla en vez de
  salir por la red normal.
- **DNS**: el agente resuelve los nombres con los servidores de la VPN
  (`DNS =` de WireGuard, `dhcp-option DNS` de OpenVPN, los que da el servidor
  en openconnect, openfortivpn e IPsec), a través del túnel.
- **WireGuard** lo configura el propio agente (config estilo wg-quick). El
  resto de clientes se ejecutan con `cefiro-terminal-vm-agent nsrun`, en namespaces de red,
  montaje y PID propios, con `/etc` y `/run` privados:
  - **OpenVPN**, con el hook `cefiro-terminal-vm-agent ovpn-up`.
  - **openconnect** (AnyConnect, GlobalProtect, Ivanti/Pulse, Fortinet, F5,
    Array), con `cefiro-terminal-vm-agent vpnc-script` en lugar de vpnc-scripts.
  - **openfortivpn** con pppd.
  - **strongSwan** (IKEv2): `cefiro-terminal-vm-agent ipsec-run` crea la interfaz XFRM
    `ipsec0`, arranca un charon propio y carga el `swanctl.conf`; su hook
    `ipsec-updown` enruta los selectores remotos por `ipsec0`.
- **Preguntas del cliente**: si un cliente deja una línea a medias que acaba
  en `:` o `?` y espera (contraseña, código OTP, «push»), `gw_list` la muestra
  como `prompt` y `gw_input` le envía la respuesta.
- La raíz es una imagen EROFS de solo lectura; nada persiste entre arranques.

## Protocolo de control

JSON por líneas en el puerto vsock 1024 (TCP con QEMU). Cada petición recibe
una respuesta `{"ok":true,…}` o `{"ok":false,"error":"…"}`:

| Petición | Qué hace |
|---|---|
| `{"op":"ping"}` | Versión del agente |
| `{"op":"set_time","unix_ms":…}` | Pone en hora la VM (no tiene reloj propio) |
| `{"op":"gw_up","id":"a","vpn":{"type":"wireguard","config":"…"}}` | Crea un gateway. Tipos: `wireguard`, `openvpn` (`config`, `files`), `openconnect` (`protocol`, `server`, `user`, `password`, `authgroup`, `usergroup`, `servercert`, `cookie`), `openfortivpn` (`server`, `user`, `password`, `trusted_cert`), `ipsec` (`config` de swanctl, `files` en base64), `command` (`argv`), `none` (sin VPN, solo pruebas) |
| `{"op":"gw_input","id":"a","text":"123456"}` | Responde a la pregunta pendiente del cliente VPN |
| `{"op":"gw_down","id":"a"}` | Lo elimina |
| `{"op":"gw_kick"}` | Tras dormir o cambiar de red el Mac: WireGuard cambia de puerto de origen, openconnect y OpenVPN reconectan |
| `{"op":"gw_list"}` / `{"op":"gw_log","id":"a"}` | Estado y registro |
| `{"op":"stats"}` | Carga de la VM para las gráficas de Ajustes: tiempo de CPU acumulado (`cpu_total`, `cpu_idle`, en *ticks*) y memoria (`mem_total_kib`, `mem_available_kib`) |
| `{"op":"connect","gw":"a","host":"srv","port":22}` | Abre una conexión TCP desde el gateway; tras el `ok` la conexión pasa a ser una tubería de bytes |
| `{"op":"exec","argv":[…]}` | Diagnóstico |
| `{"op":"poweroff"}` | Apaga la VM |

## Construir la imagen (Linux)

Lo hace el workflow `.github/workflows/vm-image.yml` en cada cambio de `vm/`
(artefacto `cefiro-terminal-vm-image`). A mano, en Ubuntu 24.04:

```bash
sudo apt-get install gcc-aarch64-linux-gnu make flex bison bc libssl-dev \
    erofs-utils busybox-static qemu-system-arm linux-source-6.8.0
rustup target add aarch64-unknown-linux-musl
vm/image/build-all.sh          # → vm/out/Image, vm/out/rootfs.erofs
AGENT=vm/target/aarch64-unknown-linux-musl/release/cefiro-terminal-vm-agent NAME=rootfs-test.erofs \
    EXTRA_PACKAGES=ocserv vm/image/build-rootfs.sh   # variante con ocserv para la prueba
vm/image/test-e2e.py           # arranca la VM en QEMU y prueba los túneles, el kill switch y el aislamiento
vm/image/run-qemu.sh           # consola de la VM; el agente queda en 127.0.0.1:10240
```

El kernel es el 6.8 de Ubuntu (`linux-source`) con una configuración mínima
(`image/kernel.config`, todo integrado, sin módulos ni initramfs). Los paquetes
del rootfs se descargan de `ports.ubuntu.com` (arm64) y solo se desempaquetan.

## Licencias

El kernel y el rootfs llevan software GPL/LGPL, así que cada release debe acompañarse de su
código fuente. `build-kernel.sh` deja en `out/` la licencia del kernel (`licenses/linux/`) y
su versión (`kernel-source.txt`); `build-rootfs.sh`, el `copyright` de cada paquete
(`licenses/rootfs/`, también dentro de la imagen) y sus paquetes fuente
(`rootfs-sources.txt`). Con `SOURCES_DIR` definido, ambos descargan además ese código fuente
(tarball del kernel y paquetes fuente de Ubuntu); el workflow de release lo publica como
`Cefiro-Terminal-<versión>-vm-sources.tar` y `scripts/bundle.sh` copia los avisos a
`Cefiro Terminal.app/Contents/Resources/licenses/vm/`.

## Probar en el Mac (Apple silicon)

```bash
cd vm
# copia aquí Image y rootfs.erofs (artefacto de CI) en out/
image/fetch-gvproxy.sh         # o usa el gvproxy de podman
cargo run --release -p cefiro-terminal-vmm -- run --up casa=wireguard:/ruta/wg0.conf --socks casa=127.0.0.1:1080
```

La primera vez `cefiro-terminal-vmm` se copia a `~/Library/Application Support/Cefiro Terminal/bin`
y se firma con el permiso `com.apple.security.virtualization`. Con la VM en
marcha, en Cefiro Terminal basta un gateway SOCKS5 a `127.0.0.1:1080` para que un perfil
salga por esa VPN. Otra terminal puede hablar con el agente:

```bash
cargo run -p cefiro-terminal-vmm -- ctl '{"op":"gw_list"}'
```

Sockets y registros quedan en `/tmp/cefiro-terminal-vm-<uid>/` (`control.sock`,
`gvproxy.log`).
