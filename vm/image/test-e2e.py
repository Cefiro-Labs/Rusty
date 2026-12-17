#!/usr/bin/env python3
"""End-to-end test of the gateway VM under QEMU (Linux host, no Mac needed).

Boots vm/out/{Image,rootfs.erofs} with run-qemu.sh and drives cefiro-terminal-vm-agent over
its control protocol. Inside the VM it builds a fake "internet" namespace with
a WireGuard server and two web servers, then checks:

- a WireGuard gateway reaches the private web server through the tunnel and
  resolves names with the DNS server the VPN configuration gives;
- the kill switch: the gateway can never reach the internet directly, not
  even the VPN server's own address, and nothing leaks once the tunnel drops;
- several gateways at once, each isolated from the others;
- a `command` VPN runs in its own namespaces with a private resolv.conf;
- openconnect against ocserv (AnyConnect protocol) with password plus a TOTP
  code answered through the agent's prompt, and strongSwan (IKEv2, EAP and
  NAT traversal) against a second charon, both handing out the same subnet;
- after a (simulated) wake-up, gw_kick renews the tunnels and they work;
- openfortivpn starts and fails with a clear log against a server that is
  not a FortiGate.

The ocserv server is not part of the shipped image: the test boots a variant
built with EXTRA_PACKAGES=ocserv (ROOTFS, default $OUT/rootfs-test.erofs, or
the plain image, skipping the openconnect checks, when there is none).
Certificates come from the host's openssl.

Usage: OUT=/path/to/out ./test-e2e.py
"""

import base64
import hashlib
import hmac
import json
import os
import socket
import struct
import tempfile
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
PORT = int(os.environ.get("PORT", "10240"))
OUT = os.environ.get("OUT", os.path.join(HERE, "..", "out"))
OTP_SECRET = bytes.fromhex("3132333435363738393031323334353637383930")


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


def totp(secret, t=None):
    counter = int((time.time() if t is None else t) // 30)
    mac = hmac.new(secret, struct.pack(">Q", counter), hashlib.sha1).digest()
    off = mac[-1] & 0x0F
    return "%06d" % ((struct.unpack(">I", mac[off:off + 4])[0] & 0x7FFFFFFF) % 1000000)


def make_certs():
    """A test CA and a server certificate for vpn.test / 203.0.113.2."""
    d = tempfile.mkdtemp()

    def ossl(*args):
        subprocess.run(["openssl", *args], cwd=d, check=True, capture_output=True)

    ossl("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", "ca.key", "-out", "ca.pem",
         "-days", "2", "-subj", "/CN=Cefiro Terminal test CA")
    ossl("req", "-newkey", "rsa:2048", "-nodes", "-keyout", "server.key", "-out", "server.csr",
         "-subj", "/CN=vpn.test")
    with open(os.path.join(d, "ext"), "w") as f:
        f.write("subjectAltName=DNS:vpn.test,IP:203.0.113.2\nextendedKeyUsage=serverAuth\n")
    ossl("x509", "-req", "-in", "server.csr", "-CA", "ca.pem", "-CAkey", "ca.key", "-CAcreateserial",
         "-out", "server.pem", "-days", "2", "-extfile", "ext")
    der = subprocess.run(f"openssl x509 -in {d}/server.pem -pubkey -noout | openssl pkey -pubin -outform der",
                         shell=True, check=True, capture_output=True).stdout
    pin = "pin-sha256:" + base64.b64encode(hashlib.sha256(der).digest()).decode()
    files = {n: open(os.path.join(d, n)).read() for n in ("ca.pem", "server.pem", "server.key")}
    pw_hash = subprocess.run(["openssl", "passwd", "-6", "secreto"], check=True, capture_output=True,
                             text=True).stdout.strip()
    return files, pin, pw_hash


def put(agent, path, content):
    b64 = base64.b64encode(content.encode()).decode()
    agent.sh(f"mkdir -p $(dirname {path}); echo {b64} | base64 -d > {path}")


def wait_gateway(agent, gw, until, timeout=40):
    """Polls gw_list until `until(gateway)` holds; returns the gateway."""
    start = time.time()
    g = None
    while time.time() - start < timeout:
        g = {x["id"]: x for x in agent.ok("gw_list")["gateways"]}.get(gw)
        if g and until(g):
            return g
        time.sleep(0.5)
    return g


def gw_log(agent, gw):
    return "\n".join(agent.ok("gw_log", id=gw)["lines"][-15:])


OCSERV_CONF = """auth = "plain[passwd=/tmp/oc/passwd,otp=/tmp/oc/otp]"
tcp-port = 443
udp-port = 443
run-as-user = nobody
run-as-group = nogroup
socket-file = /tmp/oc/ocserv.sock
pid-file = /tmp/oc/ocserv.pid
server-cert = /tmp/oc/server.pem
server-key = /tmp/oc/server.key
isolate-workers = false
max-clients = 8
keepalive = 30
dpd = 60
try-mtu-discovery = false
device = vpns
ipv4-network = 10.77.0.0/24
dns = 10.66.0.1
route = default
cisco-client-compat = true
use-occtl = false
"""

SWAN_SERVER_CONF = """include /etc/strongswan.d/*.conf
charon {
  load = random nonce openssl aes sha1 sha2 hmac gmp pem pkcs1 pkcs8 x509 revocation constraints pubkey kernel-netlink socket-default vici updown attr eap-identity eap-mschapv2
  plugins {
    vici {
      socket = unix:///tmp/ss/charon.vici
    }
  }
  filelog {
    /tmp/ss/log {
      default = 1
    }
  }
}
"""

SWANCTL_SERVER = """connections {
  srv {
    local_addrs = 203.0.113.2
    pools = pool4
    send_certreq = no
    local {
      auth = pubkey
      certs = server.pem
      id = vpn.test
    }
    remote {
      auth = eap-mschapv2
      eap_id = %any
    }
    children {
      net {
        local_ts = 0.0.0.0/0
      }
    }
  }
}
pools {
  pool4 {
    # same /24 as ocserv's clients (both servers share the fake internet here)
    addrs = 10.77.0.200-10.77.0.220
    dns = 10.66.0.1
  }
}
secrets {
  eap-bob {
    id = bob
    secret = "clave-ipsec"
  }
}
"""

# What Cefiro Terminal generates for an IKEv2 + EAP gateway (ipsec_request in vm/vmm/src/vpn.rs).
SWANCTL_CLIENT = """connections {
  cefiro-terminal {
    version = 2
    remote_addrs = "203.0.113.2"
    vips = 0.0.0.0
    if_id_in = 82
    if_id_out = 82
    dpd_delay = 30s
    local {
      auth = eap
      eap_id = "bob"
    }
    remote {
      auth = pubkey
      id = "vpn.test"
    }
    children {
      cefiro-terminal {
        remote_ts = 0.0.0.0/0
        if_id_in = 82
        if_id_out = 82
        set_mark_out = 0/0x1
        updown = /usr/sbin/cefiro-terminal-vm-agent ipsec-updown
        start_action = start
        dpd_action = restart
      }
    }
  }
}
secrets {
  eap-cefiro-terminal {
    id = "bob"
    secret = "clave-ipsec"
  }
}
"""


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
nft insert rule ip cefiro_terminal forward iifname "rgw*" oifname tnet0 accept
nft add rule ip cefiro_terminal postrouting ip saddr 198.18.0.0/15 oifname tnet0 masquerade
cat s.pub; cat c.key
"""


def main():
    env = dict(os.environ, PORT=str(PORT))
    test_rootfs = os.environ.get("ROOTFS", os.path.join(OUT, "rootfs-test.erofs"))
    with_ocserv = os.path.exists(test_rootfs)
    if with_ocserv:
        env["ROOTFS"] = test_rootfs
    qemu = subprocess.Popen([os.path.join(HERE, "run-qemu.sh")], env=env, stdin=subprocess.DEVNULL,
                            stdout=open("/tmp/cefiro-terminal-vm-console.log", "w"), stderr=subprocess.STDOUT)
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
            raise RuntimeError("the VM did not answer (see /tmp/cefiro-terminal-vm-console.log)")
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

        certs, pin, pw_hash = make_certs()
        if with_ocserv:
            put(agent, "/tmp/oc/ocserv.conf", OCSERV_CONF)
            for name in ("server.pem", "server.key"):
                put(agent, f"/tmp/oc/{name}", certs[name])
            put(agent, "/tmp/oc/passwd", f"alice:*:{pw_hash}\n")
            put(agent, "/tmp/oc/otp", f"HOTP/T30/6 alice - {OTP_SECRET.hex()}\n")
            agent.sh("ip netns exec inet ocserv -c /tmp/oc/ocserv.conf > /tmp/oc/log 2>&1; sleep 1; "
                     "cat /tmp/oc/log; ip netns exec inet busybox netstat -ltn")
            agent.ok("gw_up", id="oc", vpn={"type": "openconnect", "protocol": "anyconnect",
                                            "server": "203.0.113.2", "user": "alice", "password": "secreto",
                                            "servercert": pin})
            g = wait_gateway(agent, "oc", lambda g: g.get("prompt") or g["state"] != "starting")
            check("openconnect: pide el código OTP", bool(g and g.get("prompt")), f"{g}\n{gw_log(agent, 'oc')}")
            if g and g.get("prompt"):
                agent.ok("gw_input", id="oc", text=totp(OTP_SECRET))
            g = wait_gateway(agent, "oc", lambda g: g["state"] != "starting")
            check("openconnect: túnel activo tras el OTP", bool(g) and g["state"] == "up",
                  f"{g}\n{gw_log(agent, 'oc')}")
            ok, body = http_get("oc", "10.66.0.1")
            check("openconnect: web privada por el túnel", ok and "por-el-tunel" in body, body)
            check("openconnect: DNS de la VPN", bool(g) and g["dns"] == ["10.66.0.1"], g)
            ok, err = http_get("oc", "203.0.113.2")
            check("openconnect: kill switch, el servidor VPN no es accesible directo", not ok, err)
        else:
            print("SKIP openconnect (no hay imagen de prueba con ocserv)")

        print("… servidor strongSwan")
        put(agent, "/tmp/ss/strongswan.conf", SWAN_SERVER_CONF)
        put(agent, "/tmp/ss/swanctl/swanctl.conf", SWANCTL_SERVER)
        put(agent, "/tmp/ss/swanctl/x509/server.pem", certs["server.pem"])
        put(agent, "/tmp/ss/swanctl/private/server.key", certs["server.key"])
        agent.sh("STRONGSWAN_CONF=/tmp/ss/strongswan.conf busybox start-stop-daemon -S -b -m -p /tmp/ss/nsrun.pid -x /usr/sbin/cefiro-terminal-vm-agent "
                 "-- nsrun /run/netns/inet -- /usr/lib/ipsec/charon; "
                 "for i in $(seq 50); do [ -S /tmp/ss/charon.vici ] && break; sleep 0.2; done; "
                 "SWANCTL_DIR=/tmp/ss/swanctl STRONGSWAN_CONF=/tmp/ss/strongswan.conf "
                 "swanctl --load-all --uri unix:///tmp/ss/charon.vici || { sleep 1; cat /tmp/ss/log; exit 1; }")
        print("… gateway IPsec")
        files = {"x509ca/ca.pem": base64.b64encode(certs["ca.pem"].encode()).decode()}
        agent.ok("gw_up", id="ipsec", vpn={"type": "ipsec", "config": SWANCTL_CLIENT, "files": files})
        g = wait_gateway(agent, "ipsec", lambda g: g["state"] != "starting")
        check("IPsec: túnel activo (IKEv2, EAP, NAT-T)", bool(g) and g["state"] == "up",
              f"{g}\n{gw_log(agent, 'ipsec')}\n{agent.sh('tail -20 /tmp/ss/log')}")
        ok, body = http_get("ipsec", "10.66.0.1")
        check("IPsec: web privada por el túnel", ok and "por-el-tunel" in body, body)
        check("IPsec: DNS de la VPN", bool(g) and g["dns"] == ["10.66.0.1"], g)
        ok, err = http_get("ipsec", "203.0.113.2")
        check("IPsec: kill switch, el servidor VPN no es accesible directo", not ok, err)
        if with_ocserv:
            idx = {x["id"]: x["index"] for x in agent.ok("gw_list")["gateways"]}
            oc_addr = agent.sh(f"ip -n rgw{idx['oc']} -4 -br addr show dev tun0")
            ss_addr = agent.sh(f"ip -n rgw{idx['ipsec']} -4 -br addr show dev ipsec0")
            check("openconnect e IPsec a la vez con la misma subred",
                  "10.77.0." in oc_addr and "10.77.0." in ss_addr, oc_addr + ss_addr)

        if with_ocserv:
            kicked = agent.ok("gw_kick")["kicked"]
            check("tras el reposo: openconnect se renueva", "oc" in kicked, kicked)
            time.sleep(2)
            g = wait_gateway(agent, "oc", lambda g: g["state"] == "up", 40)
            ok, body = http_get("oc", "10.66.0.1")
            check("tras el reposo: openconnect vuelve a funcionar", ok and "por-el-tunel" in body,
                  f"{body}\n{gw_log(agent, 'oc')}")

        agent.ok("gw_up", id="forti", vpn={"type": "openfortivpn", "server": "203.0.113.2:443",
                                           "user": "alice", "password": "x"})
        g = wait_gateway(agent, "forti", lambda g: g["state"].startswith("down"))
        log = gw_log(agent, "forti")
        check("openfortivpn: falla con un error claro ante un servidor que no es Fortinet",
              bool(g) and g["state"].startswith("down") and "ERROR" in log, f"{g}\n{log}")

        gws = [g["id"] for g in agent.ok("gw_list")["gateways"]]
        for gw in gws:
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
