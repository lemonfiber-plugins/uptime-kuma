"""Ask the adapter who holds a real service, with accounts of every kind in it."""
import base64, http.cookiejar, json, os, re, secrets, subprocess, sys, tempfile, time, tomllib
import urllib.error, urllib.parse, urllib.request

NEW, PLUGIN = sys.argv[1], sys.argv[2]
SERVICES = tomllib.load(open("plugin.toml", "rb"))["service"]
UP = next(s for s in SERVICES if "fronts" not in s)
OLD = next(s for s in SERVICES if "fronts" in s)
OLD = f"{OLD['image']}@{OLD['digest']}"
PORT = UP.get("listens", UP["port"])
ODD = "Pä \"ss\":w/ørd9 '&=+!" + secrets.token_hex(4)
MINTED = "Ab-" + secrets.token_hex(12) + "1"
OURS = secrets.token_hex(16) + ("@komga.invalid" if PLUGIN == "komga" else "")
at = lambda name: name + "@example.org"
THEIRS, MEMBER, NOBODY = at("jane"), at("reader"), at("nobody")
API_KEY = secrets.token_hex(16)
bad = []

def sh(*a, **k):
    return subprocess.run(a, capture_output=True, text=True, **k)

def call(url, method="GET", body=None, headers=None, opener=None):
    data = body if body is None or isinstance(body, bytes) else json.dumps(body).encode()
    h = dict(headers or {})
    if data is not None: h.setdefault("Content-Type", "application/json")
    try:
        with (opener or urllib.request.build_opener()).open(urllib.request.Request(url, data, h, method=method), timeout=60) as r:
            return r.status, r.read().decode(errors="replace")
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode(errors="replace")
    except OSError as e:
        return 0, type(e).__name__

def adapter(image, name, password, operation="owner"):
    at = tempfile.mkdtemp(); key = secrets.token_hex(24)
    for file, text in (("lemonfiber.key", key), ("upstream.json", json.dumps({"username": name, "password": password, "api_key": API_KEY}))):
        with open(f"{at}/{file}", "w") as f: f.write(text)
        os.chmod(f"{at}/{file}", 0o600)
    sh("docker", "rm", "-f", "adapter")
    ran = sh("docker", "run", "-d", "--name", "adapter", "--network", "real", "-p", "18080:8080", "--user", f"{os.getuid()}:{os.getgid()}", "--read-only", "-v", f"{at}:/config:ro", image)
    assert ran.returncode == 0, ran.stderr
    for _ in range(30):
        status, body = call(f"http://127.0.0.1:18080/lemonfiber/owner.claim/v1/{operation}", "POST", b"{}", {"Authorization": f"Bearer {key}", "Accept": "application/json"})
        if status: break
        time.sleep(1)
    logs = sh("docker", "logs", "adapter"); logs = logs.stdout + logs.stderr
    if password in body + logs or json.dumps(password)[1:-1] in body + logs or name in body + logs:
        bad.append(f"{operation}: the answer or the log holds the account")
    return status, body.strip()

def expect(what, got, want):
    ok = want(got) if callable(want) else got == (200, json.dumps(want))
    print("ok  " if ok else "BAD ", what, "->", got, flush=True)
    if not ok: bad.append(what)

base = "http://127.0.0.1:18081"
sh("docker", "network", "create", "real")
declared = {k: API_KEY if isinstance(v, dict) and "secret" in v else v for k, v in UP.get("env", {}).items()}
volumes = ["--user", f"{os.getuid()}:{os.getgid()}", "-v", f"{tempfile.mkdtemp()}:/config"] if UP.get("user_mode") == "uid" else ["-v", "/config", "-v", "/metadata"]
env = [part for k, v in declared.items() if not isinstance(v, dict) for part in ("-e", f"{k}={v}")]
ran = sh("docker", "run", "-d", "--name", "upstream", "--network", "real", "--network-alias", UP["id"], "-p", f"18081:{PORT}", *env, *volumes, f"{UP['image']}@{UP['digest']}")
assert ran.returncode == 0, ran.stderr
for _ in range(180):
    if call(base + UP["health"]["path"])[0] == 200: break
    time.sleep(1)
else:
    print(sh("docker", "logs", "--tail", "60", "upstream")); sys.exit("the service did not come up")

if PLUGIN == "calibre-web-automated":
    expect("the published administrator, given as an account, holds it for nobody", adapter(NEW, "admin", "admin123"), "open")
    time.sleep(61)
if PLUGIN in ("nzbhydra2", "uptime-kuma"):
    print("claimed as somebody's own account:", adapter(NEW, THEIRS, ODD, "claim"))
    for _ in range(60):
        got = adapter(NEW, THEIRS, ODD)
        if got == (200, '"ours"'): break
        time.sleep(3)
    expect("an administrator of the operator's own, any marks in the password", got, "ours")
    expect("a wrong password", adapter(NEW, THEIRS, ODD + "x"), "theirs")
    expect("a name nobody has", adapter(NEW, NOBODY, ODD), "theirs")
    expect("BEFORE: the same administrator is not even tried", adapter(OLD, THEIRS, ODD), lambda got: got[0] != 200)
    print("BAD:", bad) if bad else print("all as expected")
    sys.exit(1 if bad else 0)
expect("an empty one is claimed", adapter(NEW, OURS, MINTED, "claim"), "ours")

def made(name, admin):
    if PLUGIN == "audiobookshelf":
        _, body = call(base + "/login", "POST", {"username": OURS, "password": MINTED}, {"x-return-tokens": "true"})
        token = json.loads(body)["user"]["accessToken"]
        return call(base + "/api/users", "POST", {"username": name, "password": ODD, "type": "admin" if admin else "user", "isActive": True}, {"Authorization": f"Bearer {token}"})[0]
    if PLUGIN == "navidrome":
        token = json.loads(call(base + "/auth/login", "POST", {"username": OURS, "password": MINTED})[1])["token"]
        return call(base + "/api/user", "POST", {"userName": name, "name": name, "password": ODD, "isAdmin": admin}, {"X-ND-Authorization": f"Bearer {token}"})[0]
    if PLUGIN == "bindery":
        return call(base + "/api/v1/auth/users", "POST", {"username": name, "password": ODD, "role": "admin" if admin else "user"}, {"X-Api-Key": API_KEY})[0]
    if PLUGIN == "komga":
        basic = base64.b64encode(f"{OURS}:{MINTED}".encode()).decode()
        return call(base + "/api/v2/users", "POST", {"email": name, "password": ODD, "roles": ["ADMIN"] if admin else ["PAGE_STREAMING"]}, {"Authorization": f"Basic {basic}"})[0]
    form = {"Content-Type": "application/x-www-form-urlencoded"}
    token = lambda page: re.search(r'name="csrf_token"[^>]*value="([^"]+)"', page).group(1)
    fields = {"name": name, "email": name, "password": ODD, "default_language": "all", "locale": "en", "viewer_role": "on"}
    if admin: fields["admin_role"] = "on"
    fields["csrf_token"] = token(call(base + "/admin/user/new", opener=WEB)[1])
    status, page = call(base + "/admin/user/new", "POST", urllib.parse.urlencode(fields).encode(), form, WEB)
    said = re.search(r'alert-danger[^>]*>([^<]*)', page)
    return 200 if status == 200 and not said else (status, said and said.group(1))

if PLUGIN == "calibre-web-automated":
    WEB = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))
    page = call(base + "/login", opener=WEB)[1]
    call(base + "/login", "POST", urllib.parse.urlencode({"csrf_token": re.search(r'name="csrf_token"[^>]*value="([^"]+)"', page).group(1), "username": OURS, "password": MINTED, "next": "/"}).encode(), {"Content-Type": "application/x-www-form-urlencoded"}, WEB)
for name, admin in ((THEIRS, True), (MEMBER, False)):
    status = made(name, admin)
    assert status in (200, 201), (name, status)

pause = lambda: time.sleep({"calibre-web-automated": 61, "navidrome": 25}.get(PLUGIN, 0))
expect("ours, claimed before", adapter(NEW, OURS, MINTED), "ours")
expect("an administrator of the operator's own, any marks in the password", adapter(NEW, THEIRS, ODD), "ours")
expect("a member", adapter(NEW, MEMBER, ODD), "theirs")
pause()
expect("a wrong password", adapter(NEW, THEIRS, ODD + "x"), "theirs")
pause()
expect("a name nobody has", adapter(NEW, NOBODY, ODD), "theirs")
pause()
expect("BEFORE: the same administrator is not even tried", adapter(OLD, THEIRS, ODD), lambda got: got[0] != 200)
SECOND = secrets.token_hex(16) + ("@komga.invalid" if PLUGIN == "komga" else "")
plain = "Ab-" + secrets.token_hex(8) + "1"; ODD = plain
status = made(SECOND, False); assert status in (200, 201), status
expect("BEFORE: a member was taken for ours", adapter(OLD, SECOND, plain), "theirs" if PLUGIN == "navidrome" else "ours")
pause()
expect("NOW: that member is not", adapter(NEW, SECOND, plain), "theirs")

if PLUGIN == "komga":
    say = lambda p: call(base + "/api/v2/users/me", headers={"Authorization": "Basic " + base64.b64encode(f"{THEIRS}:{p}".encode()).decode()})[0]
    began = time.time(); wrong = [say(secrets.token_hex(8)) for _ in range(100)]
    print("100 wrong passwords in %.1f s:" % (time.time() - began), {s: wrong.count(s) for s in set(wrong)})
    print("ours straight after:", adapter(NEW, OURS, MINTED))
print("BAD:", bad) if bad else print("all as expected")
sys.exit(1 if bad else 0)
