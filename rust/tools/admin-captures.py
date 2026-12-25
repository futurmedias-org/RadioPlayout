#!/usr/bin/env python3
"""Captures de l'administration web par un vrai Chromium, pour comparer le serveur C# et le serveur Rust pixel a pixel.

    RADIO_ADMIN_OPEN=/tmp/port cargo test -p radio-server-api --test admin_pages -- --ignored ouverte &
    admin-captures.py prendre "$(cat /tmp/port)" dossier-rust ; rm /tmp/port
    (la meme chose avec RADIO_ADMIN_REFERENCE=<dossier>/Radio.Server.Tests.dll, dans dossier-csharp)
    admin-captures.py comparer dossier-csharp dossier-rust

Rien a installer : la bibliotheque standard de Python et `chromium-headless-shell` (ou `CHROMIUM=<programme>`).
"""
import base64, difflib, http.client, json, os, re, socket, subprocess, sys, tempfile, urllib.parse, urllib.request

PAGES = {
    "connexion": "/admin/login", "tableau": "/admin?station=RADIO", "stations": "/admin/stations", "diffusion": "/admin/diffusion?station=RADIO",
    "sortie": "/admin/diffusion/sortie?station=RADIO&id=1", "stereotool": "/admin/stereotool?station=RADIO", "piges": "/admin/piges?station=RADIO",
    "stockage": "/admin/piges/s3", "mediatheque": "/admin/mediatheque?station=RADIO", "voix": "/admin/voicetracks?station=RADIO", "alertes": "/admin/alertes",
    "webhook": "/admin/alertes/webhook?id=1", "comptes": "/admin/comptes", "compte": "/admin/comptes/prog", "journal": "/admin/journal",
    "postes": "/admin/postes", "mon-compte": "/admin/mon-compte", "refus": "/admin/refus?droit=stations.creer",
}
# Largeur, theme du systeme, theme force par le formulaire.
VIEWS = {"clair": (1280, "light", None), "sombre": (1280, "dark", None), "force-sombre": (1280, "light", "dark"), "etroit": (390, "dark", None)}

# Ce qui depend de l'instant : dates, durees, place libre, dossier de l'essai.
FREEZE = r"""(() => {
  const w = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  while (w.nextNode()) w.currentNode.data = w.currentNode.data
    .replace(/\d\d\/\d\d\/\d{4} \d\d:\d\d/g, '01/01/2030 12:00').replace(/\d\d\/\d\d \d\d:\d\d/g, '01/01 12:00').replace(/\d\d:\d\d:\d\d/g, '12:00:00')
    .replace(/\d+ min \d\d s/g, '10 min 00 s').replace(/\d[\d,]* (o|[KMGT]io)\b/g, '10,0 Gio').replace(/\d\d\.mp3/, '00.mp3')
    .replace(/depuis \d\d:\d\d/g, 'depuis 00:00').replace(/^\d+$/, '0').replace(/\/[^ ]*radio-api-[0-9a-f]+/g, '/dossier').replace(/127\.0\.0\.1:\d+/g, '127.0.0.1:1');
  for (const i of document.querySelectorAll('input')) i.value = i.value.replace(/\/[^ ]*radio-api-[0-9a-f]+/g, '/dossier').replace(/127\.0\.0\.1:\d+/g, '127.0.0.1:1');
  return document.fonts.ready.then(() => [...document.fonts].filter(f => f.status === 'loaded').map(f => f.family + f.weight).sort().join(' '));
})()"""

DIFF = r"""(async () => {
  const [a, b] = await Promise.all([A, B].map(async d => createImageBitmap(await (await fetch('data:image/png;base64,' + d)).blob())));
  if (a.width !== b.width || a.height !== b.height) return `${a.width}x${a.height} et ${b.width}x${b.height}`;
  const [x, y] = [a, b].map(i => { const c = new OffscreenCanvas(i.width, i.height).getContext('2d'); c.drawImage(i, 0, 0); return c.getImageData(0, 0, i.width, i.height).data; });
  let n = 0, first = -1;
  for (let i = 0; i < x.length; i += 4) if (x[i] !== y[i] || x[i+1] !== y[i+1] || x[i+2] !== y[i+2]) { if (!n) first = i / 4; n++; }
  return n ? `${n} pixels, le premier en ${first % a.width},${Math.floor(first / a.width)}` : '';
})()"""


class Browser:
    def __init__(self):
        program = os.environ.get("CHROMIUM", "chromium-headless-shell")
        self.profile = tempfile.TemporaryDirectory()
        args = [program, "--remote-debugging-port=0", "--no-sandbox", "--hide-scrollbars", "--force-color-profile=srgb", f"--user-data-dir={self.profile.name}", "about:blank"]
        self.process = subprocess.Popen(args, stderr=subprocess.PIPE, text=True)
        port = next(re.search(r":(\d+)/", line)[1] for line in self.process.stderr if "listening on ws" in line)
        target = json.load(urllib.request.urlopen(f"http://127.0.0.1:{port}/json"))[0]["webSocketDebuggerUrl"]
        self.socket = socket.create_connection(("127.0.0.1", int(port)))
        self.stream = self.socket.makefile("rb")
        path = urllib.parse.urlsplit(target).path
        self.socket.sendall(f"GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {base64.b64encode(os.urandom(16)).decode()}\r\nSec-WebSocket-Version: 13\r\n\r\n".encode())
        while self.stream.readline().strip():
            pass
        self.id, self.events = 0, []

    def close(self):
        # Le programme installe est souvent un script : c'est le navigateur lui-meme qui se ferme.
        self.call("Browser.close")
        self.process.wait()
        self.profile.cleanup()

    def receive(self):
        data = b""
        while True:
            head = self.stream.read(2)
            size = head[1] & 127
            if size > 125:
                size = int.from_bytes(self.stream.read(2 if size == 126 else 8), "big")
            data += self.stream.read(size)
            if head[0] & 0x80:
                return json.loads(data)

    def call(self, method, **params):
        self.id += 1
        data = json.dumps({"id": self.id, "method": method, "params": params}).encode()
        size = bytes([0x80 | len(data)]) if len(data) < 126 else b"\xfe" + len(data).to_bytes(2, "big") if len(data) < 65536 else b"\xff" + len(data).to_bytes(8, "big")
        # Masque nul : permis, et le navigateur est local.
        self.socket.sendall(b"\x81" + size + bytes(4) + data)
        while (message := self.receive()).get("id") != self.id:
            self.events.append(message)
        if "error" in message:
            raise RuntimeError(f"{method} : {message['error']}")
        return message["result"]

    def wait(self, event):
        while not any(e["method"] == event for e in self.events):
            self.events.append(self.receive())

    def evaluate(self, code):
        result = self.call("Runtime.evaluate", expression=code, awaitPromise=True, returnByValue=True)
        if "exceptionDetails" in result:
            raise RuntimeError(result["exceptionDetails"])
        return result["result"].get("value")


def login(port):
    """Les cookies d'une session de l'administrateur de l'essai."""
    http_ = http.client.HTTPConnection("127.0.0.1", port)
    http_.request("GET", "/admin/login")
    page = http_.getresponse()
    token = re.search(r'name="__af"[^>]*value="([^"]+)"', page.read().decode())[1]
    cookie = page.getheader("Set-Cookie").split(";")[0]
    form = urllib.parse.urlencode({"Username": "admin", "Password": os.environ.get("RADIO_ADMIN_PASSWORD", "motdepasse1"), "__af": token})
    http_.request("POST", "/admin/login", form, {"Content-Type": "application/x-www-form-urlencoded", "Cookie": cookie})
    answer = http_.getresponse()
    assert answer.status == 302, answer.status
    return dict(c.split(";")[0].split("=", 1) for c in [cookie, *answer.headers.get_all("Set-Cookie")])


def take(port, folder):
    os.makedirs(folder, exist_ok=True)
    cookies, b, problems, texts = login(port), Browser(), 0, {}
    try:
        for domain in ("Page", "Runtime", "Log", "Network"):
            b.call(domain + ".enable")
        for view, (width, system, forced) in VIEWS.items():
            b.call("Emulation.setDeviceMetricsOverride", width=width, height=900, deviceScaleFactor=1, mobile=False)
            b.call("Emulation.setEmulatedMedia", features=[{"name": "prefers-color-scheme", "value": system}])
            for name, path in PAGES.items():
                b.call("Network.clearBrowserCookies")
                wanted = {} if name == "connexion" else dict(cookies)
                if forced:
                    wanted["radio_theme"] = forced
                for key, value in wanted.items():
                    b.call("Network.setCookie", name=key, value=value, url=f"http://127.0.0.1:{port}/admin", path="/admin")
                b.events.clear()
                b.call("Page.navigate", url=f"http://127.0.0.1:{port}{path}")
                b.wait("Page.loadEventFired")
                fonts = b.evaluate(FREEZE)
                heights = b.evaluate("document.documentElement.scrollHeight + ' ' + document.documentElement.scrollWidth")
                height, real = map(int, heights.split())
                shot = b.call("Page.captureScreenshot", captureBeyondViewport=True, clip={"x": 0, "y": 0, "width": width, "height": height, "scale": 1})
                with open(f"{folder}/{view}-{name}.png", "wb") as file:
                    file.write(base64.b64decode(shot["data"]))
                texts[f"{view}-{name}"] = b.evaluate("document.body.innerText")
                errors = [e["params"]["entry"]["text"] for e in b.events if e["method"] == "Log.entryAdded" and name != "refus"]
                errors += [f"HTTP {e['params']['response']['status']} {e['params']['response']['url']}" for e in b.events if e["method"] == "Network.responseReceived" and e["params"]["response"]["status"] >= 400 and name != "refus"]
                if real > width:
                    errors.append(f"deborde : {real} px")
                if not fonts:
                    errors.append("aucune police chargee")
                problems += len(errors)
                print(view, name, f"{width}x{height}", *errors, sep=" ; ")
    finally:
        b.close()
    with open(f"{folder}/textes.json", "w") as file:
        json.dump(texts, file, ensure_ascii=False, indent=0)
    return problems


def compare(one, other):
    b, different = Browser(), 0
    try:
        texts = [json.load(open(os.path.join(folder, "textes.json"))) for folder in (one, other)]
        names = sorted(n for n in os.listdir(one) if n.endswith(".png"))
        for name in names:
            images = [open(os.path.join(folder, name), "rb").read() for folder in (one, other)]
            if images[0] != images[1]:
                code = DIFF.replace("[A, B]", json.dumps([base64.b64encode(i).decode() for i in images]))
                if reason := b.evaluate(code):
                    different += 1
                    lines = [t[name[:-4]].splitlines() for t in texts]
                    print(f"{name} : {reason}", *difflib.unified_diff(*lines, lineterm="", n=0), sep="\n    ")
        print(f"{len(names)} captures, {different} differentes")
    finally:
        b.close()
    return different


if __name__ == "__main__":
    what, *rest = sys.argv[1:]
    sys.exit(1 if (take(int(rest[0]), rest[1]) if what == "prendre" else compare(*rest)) else 0)
