#!/usr/bin/env python3
"""End-to-end test of the gateway VM under QEMU (Linux host, no Mac needed).

Boots vm/out/{Image,rootfs.erofs} with run-qemu.sh and drives rusty-agent over
its control protocol. Inside the VM it builds a fake "internet" namespace with
a WireGuard server and two web servers, then checks:

- a WireGuard gateway reaches the private web server through the tunnel and
  resolves names with the DNS server the VPN configuration gives;
- the kill switch: the gateway can never reach the internet directly, not
  even the VPN server's own address, and nothing leaks once the tunnel drops;
- several gateways at once, each isolated from the others;
- a `command` VPN runs in its own namespaces with a private resolv.conf.

Usage: OUT=/path/to/out ./test-e2e.py
"""

import json
import os
import socket
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
PORT = int(os.environ.get("PORT", "10240"))


class Agent:
    def __init__(self):
        self.sock = socket.create_connection(("127.0.0.1", PORT), timeout=60)
        self.file = self.sock.makefile("rwb")

    def call(self, op, **args):
        self.file.write((json.dumps({"op": op, **args}) + "\n").encode())
        self.file.flush()
        line = self.file.readline()
        if not line:
            raise RuntimeError(f"{op}: connection closed")
        return json.loads(line)

    def ok(self, op, **args):
        r = self.call(op, **args)
        if not r.get("ok"):
            raise RuntimeError(f"{op} {args}: {r.get('error')}")
        return r

    def sh(self, script):
        # busybox sh runs its own applets first; `ip` must be iproute2's
        script = 'ip() { /usr/bin/ip "$@"; }\n' + script
        r = self.ok("exec", argv=["sh", "-c", script])
        if r["status"] != 0:
            raise RuntimeError(f"script failed ({r['status']}):\n{script}\n{r['stdout']}{r['stderr']}")
        return r["stdout"]


def http_get(gw, host, port=80, path="/"):
    """GET through the agent's `connect`; returns (ok, body or error)."""
    a = Agent()
    r = a.call("connect", gw=gw, host=host, port=port)
    if not r.get("ok"):
        return False, r.get("error")
    a.file.write(f"GET {path} HTTP/1.0\r\nHost: {host}\r\n\r\n".encode())
    a.file.flush()
    data = a.file.read()
    return True, data.decode(errors="replace").split("\r\n\r\n", 1)[-1]


SETUP = r"""
set -e
cd /tmp
umask 077
wg genkey > s.key; wg pubkey < s.key > s.pub
wg genkey > c.key; wg pubkey < c.key > c.pub
# fake internet: namespace "inet" behind veth tnet0, 203.0.113.0/24
ip netns add inet
ip link add tnet0 type veth peer name eth0 netns inet
ip addr add 203.0.113.1/24 dev tnet0; ip link set tnet0 up
ip -n inet addr add 203.0.113.2/24 dev eth0
ip -n inet link set eth0 up; ip -n inet link set lo up
ip -n inet route add default via 203.0.113.1
# WireGuard server in "inet": 10.66.0.1, peer 10.66.0.2
ip -n inet link add wgs type wireguard
ip netns exec inet wg set wgs private-key s.key listen-port 51820 peer $(cat c.pub) allowed-ips 10.66.0.2/32
ip -n inet addr add 10.66.0.1/24 dev wgs; ip -n inet link set wgs up
# web servers: private (only via the tunnel) and public
mkdir -p www-priv www-pub
echo por-el-tunel > www-priv/index.html
echo internet-directo > www-pub/index.html
ip netns exec inet httpd -p 10.66.0.1:80 -h /tmp/www-priv
ip netns exec inet httpd -p 203.0.113.2:80 -h /tmp/www-pub
# let gateways reach the fake internet like they reach the uplink
nft insert rule ip rusty forward iifname "rgw*" oifname tnet0 accept
nft add rule ip rusty postrouting ip saddr 198.18.0.0/15 oifname tnet0 masquerade
cat s.pub; cat c.key
"""


def main():
    env = dict(os.environ, PORT=str(PORT))
    qemu = subprocess.Popen([os.path.join(HERE, "run-qemu.sh")], env=env, stdin=subprocess.DEVNULL,
                            stdout=open("/tmp/rusty-vm-console.log", "w"), stderr=subprocess.STDOUT)
    failures = []

    def check(name, cond, detail=""):
        print(("OK   " if cond else "FAIL ") + name + (f": {detail}" if detail and not cond else ""))
        if not cond:
            failures.append(name)

    try:
        start = time.time()
        agent = None
        while time.time() - start < 180:
            try:
                agent = Agent()
                agent.ok("ping")
                break
            except (OSError, RuntimeError, json.JSONDecodeError):
                agent = None
                time.sleep(1)
        if agent is None:
            raise RuntimeError("the VM did not answer (see /tmp/rusty-vm-console.log)")
        print(f"VM lista en {time.time() - start:.1f} s")
        agent.ok("set_time", unix_ms=int(time.time() * 1000))

        spub, ckey = agent.sh(SETUP).split()
        # DNS for the gateway: a resolver inside the tunnel answering web.corp
        agent.sh("printf 'web.corp 10.66.0.1\\n' > /tmp/dnsd.conf; "
                 "ip netns exec inet busybox start-stop-daemon -S -b -x /usr/bin/busybox -- dnsd -c /tmp/dnsd.conf -i 10.66.0.1 -v -s; "
                 "sleep 1; ip netns exec inet busybox netstat -lun || true")
        wg_conf = f"""[Interface]
PrivateKey = {ckey}
Address = 10.66.0.2/32
DNS = 10.66.0.1

[Peer]
PublicKey = {spub}
AllowedIPs = 0.0.0.0/0
Endpoint = 203.0.113.2:51820
PersistentKeepalive = 5
"""
        agent.ok("gw_up", id="wg", vpn={"type": "wireguard", "config": wg_conf})
        ok, body = http_get("wg", "10.66.0.1")
        check("WireGuard: web privada por el túnel", ok and "por-el-tunel" in body, body)
        has_dnsd = "dnsd" in agent.sh("busybox --list").split()
        if has_dnsd:
            ok, body = http_get("wg", "web.corp")
            check("WireGuard: nombre resuelto con el DNS de la VPN", ok and "por-el-tunel" in body, body)
        else:
            print("SKIP DNS de la VPN (este busybox no trae dnsd)")
        state = {g["id"]: g["state"] for g in agent.ok("gw_list")["gateways"]}["wg"]
        check("estado del túnel: up tras el handshake", state == "up", state)
        ok, err = http_get("wg", "203.0.113.2")
        check("kill switch: ni siquiera el servidor VPN es accesible directo", not ok, err)

        agent.ok("gw_up", id="directo", vpn={"type": "none"})
        ok, body = http_get("directo", "203.0.113.2")
        check("gateway sin VPN: sale directo", ok and "internet-directo" in body, body)
        agent.sh("ip netns exec rgw0 httpd -p 198.18.0.2:80 -h /tmp/www-pub")
        ok, err = http_get("directo", "198.18.0.2")
        check("aislamiento: un gateway no llega a otro", not ok, err)
        ok, err = http_get("directo", "198.18.0.1", 1024)
        check("aislamiento: un gateway no llega a los servicios de la VM", not ok, err)

        roto = wg_conf.replace("203.0.113.2:51820", "192.0.2.1:51820")
        agent.ok("gw_up", id="roto", vpn={"type": "wireguard", "config": roto})
        state = {g["id"]: g["state"] for g in agent.ok("gw_list")["gateways"]}["roto"]
        check("estado del túnel: sin handshake no está up", state.startswith("connecting"), state)
        agent.ok("gw_down", id="roto")

        agent.sh("ip -n rgw0 link del wg0")
        state = {g["id"]: g["state"] for g in agent.ok("gw_list")["gateways"]}["wg"]
        check("estado del túnel: down sin wg0", state.startswith("down"), state)
        ok, err = http_get("wg", "203.0.113.2")
        check("kill switch: túnel caído, nada sale por el enlace", not ok, err)
        ok, err = http_get("wg", "10.66.0.1")
        check("kill switch: túnel caído, la red privada tampoco", not ok, err)

        agent.ok("gw_up", id="cmd", vpn={"type": "command", "argv": [
            "sh", "-c", "echo nameserver 10.66.0.1 > /etc/resolv.conf; exec sleep 600"]})
        time.sleep(1)
        gws = {g["id"]: g for g in agent.ok("gw_list")["gateways"]}
        check("varios gateways a la vez", set(gws) == {"wg", "directo", "cmd"}, gws)
        check("VPN por orden: resolv.conf privado", gws["cmd"]["dns"] == ["10.66.0.1"], gws["cmd"])
        root_resolv = agent.sh("cat /etc/resolv.conf")
        check("el resolv.conf de la VM no cambia", "10.66.0.1" not in root_resolv, root_resolv)

        for gw in ["wg", "directo", "cmd"]:
            agent.ok("gw_down", id=gw)
        left = agent.sh("ip netns list; ip -br link | grep rgw || true")
        check("gw_down limpia namespaces y veth", "rgw" not in left, left)
        try:
            agent.call("poweroff")
        except RuntimeError:
            pass  # the VM goes away before replying
    except Exception as e:  # noqa: BLE001
        failures.append(str(e))
        print(f"ERROR: {e}")
    finally:
        try:
            qemu.wait(timeout=15)
        except subprocess.TimeoutExpired:
            qemu.kill()
    print("\n" + ("Todo OK" if not failures else f"{len(failures)} fallos"))
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
