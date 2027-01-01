#!/usr/bin/env python3
"""Fill in App Store Connect for Velox. Standard library plus the system openssl.

  store.py check
  store.py plan
                   (the version goes on sale by itself once approved)
  store.py push --yes
                   (without --contact: no contact details, no copyright line)
  store.py register-bundle-id --yes
  store.py screenshots --yes DIR      (DIR/<locale>/*.png)
  store.py attach --yes FILE          (a file for App Review, such as a recording)
  store.py builds
  store.py select-build --yes [BUILD] (the newest processed build, or this one)
  store.py status                     (what is still missing before submitting)
  store.py submit                     (says what it would do; --yes-submit does it)

push --content-rights also declares that the app has no third-party content.

The API key is read from <key dir>/AuthKey_<KEY_ID>.p8; KEY_ID and ISSUER_ID
come from the file given by --conf or VELOX_ASC_CONF. Secrets are never printed.
"""

import argparse
import base64
import hashlib
import json
import os
import re
import struct
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

API = "https://api.appstoreconnect.apple.com"
BUNDLE_ID = "io.github.veloxmediastudio.velox"
APP_NAME = "Velox"
VERSION = "1.0.0"
PLATFORM = "IOS"
STORE = Path(__file__).resolve().parent.parent / "store"
LOCALES = ("zh-Hans", "zh-Hant", "en-US", "ja", "ko", "de-DE", "fr-FR", "it",
           "pt-BR", "ru", "es-ES", "es-MX")
EDITABLE = {"PREPARE_FOR_SUBMISSION", "DEVELOPER_REJECTED", "REJECTED",
            "METADATA_REJECTED", "INVALID_BINARY"}
# (limit, unit). Source: App Store Connect Help, "App information" and
# "Platform version information".
LIMITS = {
    "name": (30, "chars"), "subtitle": (30, "chars"),
    "promotional_text": (170, "chars"), "description": (4000, "chars"),
    "keywords": (100, "bytes"), "release_notes": (4000, "chars"),
}
REVIEW_NOTES_BYTES = 4000
# The price is free everywhere; Apple derives the other currencies from this one.
BASE_TERRITORY = "USA"
PLACEHOLDER = "TO BE FILLED IN"
URL_FIELDS = ("support_url", "privacy_url", "marketing_url")
BANNED = [r"最好", r"最强", r"第一", r"唯一", r"免费", r"价格", r"杜比", r"\bbest\b",
          r"\bfree\b", r"#1\b", r"\bnumber one\b", r"\bprice\b", r"[$¥€]\s?\d",
          r"\bdolby\b", r"\batmos\b", r"\bdts\b",
          # Best, free, first or number one and price in the other languages.
          r"最佳", r"免費", r"價格",
          r"最強", r"最良", r"ベスト", r"一番", r"ナンバーワン", r"1位", r"無料", r"価格", r"値段", r"ドルビー",
          r"최고", r"1위", r"무료", r"가격", r"돌비",
          r"\bbeste[mnrs]?\b", r"nummer (eins|1)\b", r"\bkostenlos", r"\bgratis\b", r"\bpreise?\b",
          r"\bmeilleure?s?\b", r"numéro (un|1)\b", r"\bgratuit", r"\bprix\b",
          r"\bmiglior[ei]\b", r"numero (uno|1)\b", r"\bprezzo\b",
          r"\bmelhor(es)?\b", r"número (um|1)\b", r"\bgrátis\b", r"\bpreço",
          r"\bmejor(es)?\b", r"número (uno|1)\b", r"\bprecio",
          r"\bлучш", r"номер (один|1)\b", r"№\s?1\b", r"\bбесплатн", r"\bцен(а|у|ы|ой)\b"]
# Display type by screenshot pixel size, portrait or landscape.
DISPLAY_TYPES = {
    (1320, 2868): "APP_IPHONE_67", (1290, 2796): "APP_IPHONE_67",
    (1260, 2736): "APP_IPHONE_67", (2064, 2752): "APP_IPAD_PRO_3GEN_129",
    (2048, 2732): "APP_IPAD_PRO_3GEN_129",
}


# What App Store Connect has no API for, as far as this tool goes.
BY_HAND = ("App Privacy answers are published",
           "the EU Digital Services Act trader declaration is made")
CONTENT_RIGHTS = "DOES_NOT_USE_THIRD_PARTY_CONTENT"
# A language without its own screenshots shows the primary language's, so only
# these have to have them.
SCREENSHOT_LOCALES = ("en-US", "zh-Hans")


class Fail(Exception):
    pass


# --- local files ---------------------------------------------------------

def read(path):
    return path.read_text(encoding="utf-8").strip() if path.is_file() else ""


def metadata(locale, icloud):
    folder = STORE / "metadata" / locale
    values = {key: read(folder / f"{key}.txt") for key in (*LIMITS, *URL_FIELDS)}
    if icloud:
        values["description"] += "\n\n" + read(folder / "icloud_paragraph.txt")
    return values


def conf(path, required):
    if not path:
        raise Fail("no config file given; see --help")
    file = Path(path).expanduser()
    if not file.is_file():
        raise Fail(f"config file not found: {file.name}")
    values = {}
    for line in file.read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if line and not line.startswith("#") and "=" in line:
            key, value = line.split("=", 1)
            values[key.strip()] = value.strip()
    missing = [key for key in required if not values.get(key)]
    if missing:
        raise Fail(f"{file.name} is missing: {', '.join(missing)}")
    return values


# --- token ---------------------------------------------------------------

def b64(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def der_to_raw(der):
    """An ECDSA DER signature as the 64 byte r||s that JWS ES256 wants."""
    index = 2 if der[1] < 0x80 else 2 + (der[1] & 0x7F)
    parts = []
    for _ in range(2):
        length = der[index + 1]
        number = der[index + 2:index + 2 + length].lstrip(b"\0")
        parts.append(number.rjust(32, b"\0"))
        index += 2 + length
    return b"".join(parts)


def make_token(key_id, issuer, key_file, now=None):
    now = int(now or time.time())
    header = {"alg": "ES256", "kid": key_id, "typ": "JWT"}
    claims = {"iss": issuer, "iat": now, "exp": now + 19 * 60,
              "aud": "appstoreconnect-v1"}
    text = ".".join(b64(json.dumps(p, separators=(",", ":")).encode())
                    for p in (header, claims))
    result = subprocess.run(
        ["openssl", "dgst", "-sha256", "-sign", str(key_file)],
        input=text.encode(), capture_output=True, timeout=30)
    if result.returncode != 0:
        raise Fail("openssl could not sign with the API key")
    return f"{text}.{b64(der_to_raw(result.stdout))}"


# --- API -----------------------------------------------------------------

class Client:
    def __init__(self, args):
        values = conf(args.conf, ("KEY_ID", "ISSUER_ID"))
        self.key_id, self.issuer = values["KEY_ID"], values["ISSUER_ID"]
        self.key_file = (Path(args.key_dir).expanduser()
                         / f"AuthKey_{self.key_id}.p8")
        if not self.key_file.is_file():
            raise Fail("API key file not found in the key directory")
        self.base = os.environ.get("VELOX_ASC_API", API).rstrip("/")
        # The token must not go anywhere but Apple or a local test server.
        host = urllib.parse.urlsplit(self.base).hostname
        if self.base != API and host not in ("127.0.0.1", "localhost"):
            raise Fail("VELOX_ASC_API may only point at this computer")
        self.token, self.expires = "", 0

    def call(self, method, path, body=None, query=None):
        if time.time() > self.expires:
            self.token = make_token(self.key_id, self.issuer, self.key_file)
            self.expires = time.time() + 15 * 60
        url = self.base + path
        if query:
            url += "?" + urllib.parse.urlencode(query)
        request = urllib.request.Request(
            url, method=method,
            data=None if body is None else json.dumps(body).encode(),
            headers={"Authorization": f"Bearer {self.token}",
                     "Content-Type": "application/json"})
        try:
            with urllib.request.urlopen(request, timeout=30) as response:
                raw = response.read()
        except urllib.error.HTTPError as error:
            if method == "GET" and error.code == 404:
                return {"data": None}
            try:
                detail = "; ".join(
                    f"{e.get('title', '')}: {e.get('detail', '')}"
                    for e in json.loads(error.read())["errors"])
            except (ValueError, KeyError, TypeError):
                detail = "no detail"
            raise Fail(f"{method} {path} -> HTTP {error.code}: {detail}")
        except urllib.error.URLError as error:
            raise Fail(f"{method} {path} failed: {error.reason}")
        return json.loads(raw) if raw else {}

    def get(self, path, **query):
        return self.call("GET", path, query=query or None)["data"]

    def pages(self, path, **query):
        """Every page of a list, following the links Apple gives."""
        query = query or None
        while path:
            page = self.call("GET", path, query=query)
            yield page
            link = (page.get("links") or {}).get("next")
            if link and not link.startswith(self.base + "/"):
                raise Fail("a next page link points somewhere else")
            path, query = (link[len(self.base):] if link else None), None


def resource(kind, attributes=None, ident=None, **related):
    data = {"type": kind}
    if ident:
        data["id"] = ident
    if attributes:
        data["attributes"] = attributes
    if related:
        data["relationships"] = {
            name: {"data": {"type": t, "id": i}} for name, (t, i) in related.items()}
    return {"data": data}


class Writer:
    """Reports every change, and makes it only when `apply` is set."""

    def __init__(self, client, apply):
        self.client, self.apply, self.count = client, apply, 0

    def __call__(self, label, method, path, body):
        self.count += 1
        print(("write  " if self.apply else "would  ") + label)
        if self.apply:
            return self.client.call(method, path, body).get("data")
        return None


def changed(current, wanted):
    return {k: v for k, v in wanted.items() if v and (current or {}).get(k) != v}


def find_app(client):
    for app in client.get("/v1/apps", **{"filter[bundleId]": BUNDLE_ID}) or []:
        if app["attributes"]["bundleId"] == BUNDLE_ID:
            print(f"app    {app['attributes'].get('name')} ({BUNDLE_ID})")
            return app["id"]
    raise Fail("no app with this bundle ID; create it in App Store Connect first")


def editable_version(client, app):
    versions = client.get(f"/v1/apps/{app}/appStoreVersions",
                          **{"filter[platform]": PLATFORM, "limit": 200}) or []
    open_ones = [v for v in versions if v["attributes"].get("appStoreState") in EDITABLE]
    return (open_ones[0] if open_ones else None), versions


def availability(client, write, app):
    """Where the app is sold: everywhere except the excluded territories."""
    wanted = json.loads(read(STORE / "availability.json"))
    excluded, new = set(wanted["excluded"]), wanted["new_territories"]
    codes = [t["id"] for page in client.pages("/v1/territories", limit=200)
             for t in page["data"]]
    if excluded - set(codes):
        raise Fail(f"unknown territories: {', '.join(sorted(excluded - set(codes)))}")
    now = client.get(f"/v1/apps/{app}/appAvailabilityV2")
    if not now:
        local = {code: "${" + code + "}" for code in codes}
        body = resource("appAvailabilities", {"availableInNewTerritories": new},
                        app=("apps", app))
        body["data"]["relationships"]["territoryAvailabilities"] = {"data": [
            {"type": "territoryAvailabilities", "id": local[c]} for c in codes]}
        body["included"] = [
            resource("territoryAvailabilities", {"available": c not in excluded},
                     local[c], territory=("territories", c))["data"] for c in codes]
        write(f"availability: {len(set(codes) - excluded)} of {len(codes)} territories, "
              f"not {', '.join(sorted(excluded))}; new ones "
              f"{'included' if new else 'left out'}",
              "POST", "/v2/appAvailabilities", body)
        return
    if now["attributes"].get("availableInNewTerritories") != new:
        print("by hand: the setting for new territories cannot be changed here")
    for page in client.pages(f"/v2/appAvailabilities/{now['id']}/territoryAvailabilities",
                             include="territory", limit=200):
        for item in page["data"]:
            code = item["relationships"]["territory"]["data"]["id"]
            on = code not in excluded
            if item["attributes"]["available"] != on:
                write(f"availability {code}: {'on' if on else 'off'}", "PATCH",
                      f"/v1/territoryAvailabilities/{item['id']}",
                      resource("territoryAvailabilities", {"available": on}, item["id"]))


def current_prices(client, app):
    """The customer prices that are in force for the territories set by hand."""
    schedule = client.get(f"/v1/apps/{app}/appPriceSchedule")
    if not schedule:
        return []
    found = []
    for page in client.pages(f"/v1/appPriceSchedules/{schedule['id']}/manualPrices",
                             include="appPricePoint", limit=200):
        points = {x["id"]: x["attributes"]["customerPrice"]
                  for x in page.get("included", []) if x["type"] == "appPricePoints"}
        found += [points[p["relationships"]["appPricePoint"]["data"]["id"]]
                  for p in page.get("data") or [] if not p["attributes"].get("endDate")]
    return found


def price(client, write, app):
    now = current_prices(client, app)
    if now and all(float(p) == 0 for p in now):
        return
    free = next((p["id"] for page in client.pages(
        f"/v1/apps/{app}/appPricePoints",
        **{"filter[territory]": BASE_TERRITORY, "limit": 200})
        for p in page["data"] if float(p["attributes"]["customerPrice"]) == 0), None)
    if not free:
        raise Fail("no free price point found")
    body = resource("appPriceSchedules", app=("apps", app),
                    baseTerritory=("territories", BASE_TERRITORY))
    body["data"]["relationships"]["manualPrices"] = {
        "data": [{"type": "appPrices", "id": "${free}"}]}
    body["included"] = [resource("appPrices", {"startDate": None}, "${free}",
                                 appPricePoint=("appPricePoints", free))["data"]]
    write("price: free", "POST", "/v1/appPriceSchedules", body)


def app_record(client, app):
    return client.get(f"/v1/apps/{app}")["attributes"]


def sync(client, apply, icloud, contact, rights=False):
    write = Writer(client, apply)
    app = find_app(client)
    if rights and app_record(client, app).get("contentRightsDeclaration") != CONTENT_RIGHTS:
        write("content rights: no third-party content",
              "PATCH", f"/v1/apps/{app}",
              resource("apps", {"contentRightsDeclaration": CONTENT_RIGHTS}, app))
    texts = {locale: metadata(locale, icloud) for locale in LOCALES}

    # App information: name, subtitle, privacy URL, categories, age rating.
    infos = client.get(f"/v1/apps/{app}/appInfos") or []
    info = next((i for i in infos
                 if i["attributes"].get("state", i["attributes"].get("appStoreState"))
                 != "READY_FOR_DISTRIBUTION"), None)
    if not info:
        raise Fail("no editable app information record")
    info = info["id"]

    current = {}
    categories = json.loads(read(STORE / "categories.json"))
    for name, wanted in (("primaryCategory", categories["primary"]),
                         ("secondaryCategory", categories["secondary"])):
        now = client.get(f"/v1/appInfos/{info}/{name}")
        if not now or now["id"] != wanted:
            current[name] = ("appCategories", wanted)
    if current:
        write("categories: " + ", ".join(i for _, i in current.values()),
              "PATCH", f"/v1/appInfos/{info}",
              resource("appInfos", ident=info, **current))

    have = {x["attributes"]["locale"]: x for x in
            client.get(f"/v1/appInfos/{info}/appInfoLocalizations") or []}
    for locale, text in texts.items():
        wanted = {"name": text["name"], "subtitle": text["subtitle"],
                  "privacyPolicyUrl": text["privacy_url"]}
        sync_localization(write, have.get(locale), locale, wanted,
                          "appInfoLocalizations", ("appInfo", ("appInfos", info)))

    rating = client.get(f"/v1/appInfos/{info}/ageRatingDeclaration")
    answers = json.loads(read(STORE / "age_rating.json"))
    if not rating:
        raise Fail("no age rating declaration found")
    diff = {k: v for k, v in answers.items() if rating["attributes"].get(k) != v}
    if diff:
        write(f"age rating: {', '.join(sorted(diff))}", "PATCH",
              f"/v1/ageRatingDeclarations/{rating['id']}",
              resource("ageRatingDeclarations", diff, rating["id"]))

    # The version: its texts and the notes for the reviewer.
    version, versions = editable_version(client, app)
    first = all(v["attributes"].get("appStoreState") in EDITABLE for v in versions)
    if not contact:
        print("skipped: contact details and copyright line (no --contact)")
    # Goes on sale by itself once approved.
    wanted = {"versionString": VERSION, "copyright": (contact or {}).get("COPYRIGHT"),
              "releaseType": "AFTER_APPROVAL"}
    if version:
        ident = version["id"]
        diff = changed(version["attributes"], wanted)
        if diff:
            write(f"version: {', '.join(diff)}", "PATCH", f"/v1/appStoreVersions/{ident}",
                  resource("appStoreVersions", diff, ident))
    else:
        made = write(f"create version {VERSION}", "POST", "/v1/appStoreVersions",
                     resource("appStoreVersions",
                              {**{k: v for k, v in wanted.items() if v},
                               "platform": PLATFORM},
                              app=("apps", app)))
        ident = made["id"] if made else None

    have = {}
    if ident:
        have = {x["attributes"]["locale"]: x for x in client.get(
            f"/v1/appStoreVersions/{ident}/appStoreVersionLocalizations") or []}
    for locale, text in texts.items():
        wanted = {"description": text["description"], "keywords": text["keywords"],
                  "promotionalText": text["promotional_text"],
                  "supportUrl": text["support_url"],
                  "marketingUrl": text["marketing_url"]}
        if not first:  # Apple refuses release notes on the first version.
            wanted["whatsNew"] = text["release_notes"]
        sync_localization(write, have.get(locale), locale, wanted,
                          "appStoreVersionLocalizations",
                          ("appStoreVersion", ("appStoreVersions", ident)))

    wanted = {}
    if contact:
        wanted = {"contactFirstName": contact["FIRST_NAME"],
                  "contactLastName": contact["LAST_NAME"],
                  "contactPhone": contact["PHONE"], "contactEmail": contact["EMAIL"]}
    notes = read(STORE / "review_notes.txt")
    if PLACEHOLDER in notes:
        print(f"skipped: review notes (they still say {PLACEHOLDER})")
    else:
        wanted["notes"] = notes
    detail = client.get(f"/v1/appStoreVersions/{ident}/appStoreReviewDetail") if ident else None
    if detail:
        diff = changed(detail["attributes"], wanted)
        if diff:
            write(f"review details: {', '.join(diff)}", "PATCH",
                  f"/v1/appStoreReviewDetails/{detail['id']}",
                  resource("appStoreReviewDetails", diff, detail["id"]))
    elif wanted:
        write("review details: create", "POST", "/v1/appStoreReviewDetails",
              resource("appStoreReviewDetails",
                       {**wanted, "demoAccountRequired": False},
                       appStoreVersion=("appStoreVersions", ident)))
    availability(client, write, app)
    price(client, write, app)
    print(f"{write.count} change(s) {'made' if apply else 'pending'}")


def sync_localization(write, now, locale, wanted, kind, parent):
    if now:
        diff = changed(now["attributes"], wanted)
        if diff:
            write(f"{kind} {locale}: {', '.join(diff)}", "PATCH",
                  f"/v1/{kind}/{now['id']}", resource(kind, diff, now["id"]))
    else:
        filled = {k: v for k, v in wanted.items() if v}
        write(f"{kind} {locale}: create ({', '.join(filled)})", "POST", f"/v1/{kind}",
              resource(kind, {"locale": locale, **filled}, **{parent[0]: parent[1]}))


def register_bundle_id(client):
    found = client.get("/v1/bundleIds", **{"filter[identifier]": BUNDLE_ID,
                                          "limit": 200}) or []
    if any(b["attributes"]["identifier"] == BUNDLE_ID for b in found):
        print("bundle ID is already registered")
        return
    client.call("POST", "/v1/bundleIds", resource(
        "bundleIds", {"identifier": BUNDLE_ID, "name": APP_NAME, "platform": PLATFORM}))
    print("bundle ID registered")


# --- screenshots ---------------------------------------------------------

def display_type(path):
    head = path.read_bytes()[:24]
    if head[:8] != b"\x89PNG\r\n\x1a\n":
        raise Fail(f"{path.name} is not a PNG")
    width, height = struct.unpack(">II", head[16:24])
    size = (min(width, height), max(width, height))
    if size not in DISPLAY_TYPES:
        raise Fail(f"{path.name}: {width}x{height} is not an accepted size")
    return DISPLAY_TYPES[size]


def screenshots(client, folder):
    plan = []  # Checked in full before anything is sent.
    for locale in LOCALES:
        for path in sorted((folder / locale).glob("*.png")):
            plan.append((locale, display_type(path), path))
    if not plan:
        raise Fail("no screenshots found in <dir>/<locale>/*.png")
    version, _ = editable_version(client, find_app(client))
    if not version:
        raise Fail("no editable version; run push first")
    locales = {x["attributes"]["locale"]: x["id"] for x in client.get(
        f"/v1/appStoreVersions/{version['id']}/appStoreVersionLocalizations") or []}
    sets = {}
    for locale, kind, path in plan:
        if locale not in locales:
            raise Fail(f"no {locale} localization; run push first")
        if (locale, kind) not in sets:
            found = client.get(f"/v1/appStoreVersionLocalizations/{locales[locale]}"
                               "/appScreenshotSets", limit=50) or []
            ident = next((s["id"] for s in found
                          if s["attributes"]["screenshotDisplayType"] == kind), None)
            if not ident:
                ident = client.call("POST", "/v1/appScreenshotSets", resource(
                    "appScreenshotSets", {"screenshotDisplayType": kind},
                    appStoreVersionLocalization=(
                        "appStoreVersionLocalizations", locales[locale])))["data"]["id"]
            sets[(locale, kind)] = (ident, client.get(
                f"/v1/appScreenshotSets/{ident}/appScreenshots", limit=50) or [])
        ident, existing = sets[(locale, kind)]
        upload(client, ident, existing, path, locale)


def upload(client, screenshot_set, existing, path, locale):
    data = path.read_bytes()
    checksum = hashlib.md5(data).hexdigest()
    for old in existing:
        if old["attributes"].get("fileName") != path.name:
            continue
        if old["attributes"].get("sourceFileChecksum") == checksum:
            print(f"kept   {locale}/{path.name}")
            return
        client.call("DELETE", f"/v1/appScreenshots/{old['id']}")
    send(client, "appScreenshots", path, data,
         appScreenshotSet=("appScreenshotSets", screenshot_set))
    print(f"sent   {locale}/{path.name}")


def send(client, kind, path, data, **parent):
    made = client.call("POST", f"/v1/{kind}", resource(  # 1. reserve
        kind, {"fileName": path.name, "fileSize": len(data)}, **parent))["data"]
    for part in made["attributes"]["uploadOperations"]:  # 2. upload the parts
        request = urllib.request.Request(
            part["url"], method=part["method"],
            data=data[part["offset"]:part["offset"] + part["length"]],
            headers={h["name"]: h["value"] for h in part.get("requestHeaders") or []})
        try:
            with urllib.request.urlopen(request, timeout=120):
                pass
        except urllib.error.URLError:
            raise Fail(f"upload of {path.name} failed")  # the URL is signed
    client.call("PATCH", f"/v1/{kind}/{made['id']}", resource(  # 3. commit
        kind, {"uploaded": True,
               "sourceFileChecksum": hashlib.md5(data).hexdigest()}, made["id"]))


# --- review attachment, build, submission --------------------------------

def current_version(client, app):
    version, _ = editable_version(client, app)
    if not version:
        raise Fail("no editable version; run push first")
    return version


def attach(client, path):
    data = path.read_bytes()
    version = current_version(client, find_app(client))
    detail = client.get(f"/v1/appStoreVersions/{version['id']}/appStoreReviewDetail")
    if not detail:
        raise Fail("no review details yet; run push with --contact first")
    for old in client.get(
            f"/v1/appStoreReviewDetails/{detail['id']}/appStoreReviewAttachments") or []:
        if old["attributes"].get("fileName") != path.name:
            continue
        if old["attributes"].get("sourceFileChecksum") == hashlib.md5(data).hexdigest():
            print(f"kept   {path.name}")
            return
        client.call("DELETE", f"/v1/appStoreReviewAttachments/{old['id']}")
    send(client, "appStoreReviewAttachments", path, data,
         appStoreReviewDetail=("appStoreReviewDetails", detail["id"]))
    print(f"sent   {path.name}")


def find_builds(client, app):
    """This version's uploads, newest first."""
    return client.get("/v1/builds", **{
        "filter[app]": app, "filter[preReleaseVersion.version]": VERSION,
        "filter[preReleaseVersion.platform]": PLATFORM,
        "sort": "-uploadedDate", "limit": 50}) or []


def describe(build):
    a = build["attributes"]
    return (f"build {a.get('version')}: {a.get('processingState')}"
            f"{', expired' if a.get('expired') else ''}, uploaded {a.get('uploadedDate')}")


def usable(build):
    return (build["attributes"].get("processingState") == "VALID"
            and not build["attributes"].get("expired"))


def builds(client):
    found = find_builds(client, find_app(client))
    for build in found:
        print(describe(build))
    if not found:
        print(f"no build of {VERSION} has been uploaded")


def select_build(client, number):
    app = find_app(client)
    version = current_version(client, app)
    found = [b for b in find_builds(client, app)
             if not number or b["attributes"].get("version") == number]
    if not found:
        raise Fail(f"no build {number or 'of ' + VERSION} has been uploaded")
    build = next((b for b in found if usable(b)), None)
    if not build:
        raise Fail(f"not ready: {describe(found[0])}")
    now = client.get(f"/v1/appStoreVersions/{version['id']}/build")
    if now and now["id"] == build["id"]:
        print(f"kept   {describe(build)}")
        return
    client.call("PATCH", f"/v1/appStoreVersions/{version['id']}/relationships/build",
                {"data": {"type": "builds", "id": build["id"]}})
    print(f"chosen {describe(build)}")


def missing(client, app):
    """What the API shows is still to be done before the version can be submitted."""
    found = [f"local {line}" for line in pending()]
    if app_record(client, app).get("contentRightsDeclaration") is None:
        found.append("content rights are not declared (push --content-rights)")
    version, _ = editable_version(client, app)
    if not version:
        return found + ["there is no editable version (run push)"]
    ident = version["id"]
    if version["attributes"].get("releaseType") != "AFTER_APPROVAL":
        found.append("the version is not set to release after approval (run push)")
    if not version["attributes"].get("copyright"):
        found.append("no copyright line (push --contact)")

    build = client.get(f"/v1/appStoreVersions/{ident}/build")
    if not build:
        found.append("no build is chosen (select-build)")
    else:
        if not usable(build):
            found.append(f"the chosen build cannot be used: {describe(build)}")
        if build["attributes"].get("usesNonExemptEncryption") is None:
            found.append("the build's encryption question is not answered (website)")

    locales = {x["attributes"]["locale"]: x for x in client.get(
        f"/v1/appStoreVersions/{ident}/appStoreVersionLocalizations") or []}
    for locale in LOCALES:
        if locale not in locales:
            found.append(f"{locale}: no texts (run push)")
            continue
        for key in ("description", "keywords", "supportUrl"):
            if not locales[locale]["attributes"].get(key):
                found.append(f"{locale}: no {key}")
        if locale not in SCREENSHOT_LOCALES:
            continue
        have = set()
        for shots in client.get(f"/v1/appStoreVersionLocalizations/{locales[locale]['id']}"
                                "/appScreenshotSets", limit=50) or []:
            if client.get(f"/v1/appScreenshotSets/{shots['id']}/appScreenshots", limit=50):
                have.add(shots["attributes"]["screenshotDisplayType"])
        for kind, device in (("APP_IPHONE_67", "iPhone"), ("APP_IPAD_PRO_3GEN_129", "iPad")):
            if kind not in have:
                found.append(f"{locale}: no {device} screenshots")

    detail = client.get(f"/v1/appStoreVersions/{ident}/appStoreReviewDetail")
    if not detail:
        found.append("no review details (push --contact)")
    else:
        for key in ("contactFirstName", "contactLastName", "contactPhone",
                    "contactEmail", "notes"):
            if not detail["attributes"].get(key):
                found.append(f"review details: no {key}")
        if not client.get(
                f"/v1/appStoreReviewDetails/{detail['id']}/appStoreReviewAttachments"):
            found.append("no attachment for App Review (attach)")
    if not client.get(f"/v1/apps/{app}/appAvailabilityV2"):
        found.append("no availability (run push)")
    if not current_prices(client, app):
        found.append("no price (run push)")
    return found


def report(found):
    for line in found:
        print("missing  " + line)
    for line in BY_HAND:
        print("by hand  check that " + line)
    print(f"{len(found)} thing(s) missing")


def status(client):
    found = missing(client, find_app(client))
    report(found)
    return 1 if found else 0


def submit(client, apply):
    app = find_app(client)
    version = current_version(client, app)
    found = missing(client, app)
    report(found)
    if found and apply:
        raise Fail("not submitted: see what is missing above")
    write = Writer(client, apply)
    mine = client.get("/v1/reviewSubmissions", **{
        "filter[app]": app, "filter[platform]": PLATFORM, "limit": 200}) or []
    busy = next((s for s in mine if s["attributes"].get("state") not in
                 ("READY_FOR_REVIEW", "COMPLETE")), None)
    if busy:
        raise Fail(f"a submission is already {busy['attributes'].get('state')}; "
                   "see the website")
    draft = next((s for s in mine
                  if s["attributes"].get("state") == "READY_FOR_REVIEW"), None)
    ident = draft["id"] if draft else None
    added = False
    if ident:
        for item in client.get(f"/v1/reviewSubmissions/{ident}/items",
                               include="appStoreVersion") or []:
            link = item.get("relationships", {}).get("appStoreVersion", {}).get("data")
            added = added or bool(link and link["id"] == version["id"])
    else:
        made = write("create a review submission", "POST", "/v1/reviewSubmissions",
                     resource("reviewSubmissions", {"platform": PLATFORM},
                              app=("apps", app)))
        ident = made["id"] if made else None
    if not added:
        write(f"add version {VERSION} to it", "POST", "/v1/reviewSubmissionItems",
              resource("reviewSubmissionItems",
                       reviewSubmission=("reviewSubmissions", ident),
                       appStoreVersion=("appStoreVersions", version["id"])))
    write("submit it for review", "PATCH", f"/v1/reviewSubmissions/{ident}",
          resource("reviewSubmissions", {"submitted": True}, ident))
    print("submitted" if apply else "nothing was written; --yes-submit submits")


# --- check ---------------------------------------------------------------

def problems(icloud, extra_banned=()):
    found = []
    patterns = [*BANNED, *(re.escape(word) for word in extra_banned)]
    for locale in LOCALES:
        text = metadata(locale, icloud)
        for key, value in text.items():
            where = f"{locale}/{key}"
            if not value:
                found.append(f"{where}: empty")
                continue
            if key in LIMITS:
                limit, unit = LIMITS[key]
                size = len(value.encode()) if unit == "bytes" else len(value)
                if size > limit:
                    found.append(f"{where}: {size} {unit}, limit {limit}")
            if key not in URL_FIELDS:
                for pattern in patterns:
                    if re.search(pattern, value, re.I):
                        found.append(f"{where}: banned word {pattern}")
        for key in ("name", "subtitle"):
            for other in read(STORE / "metadata" / locale / f"{key}.alternates.txt").splitlines():
                if len(other) > LIMITS[key][0]:
                    found.append(f"{locale}/{key} alternate too long: {other}")
        if len(text["name"]) < 2:
            found.append(f"{locale}/name: shorter than 2 characters")
        for word in text["keywords"].split(","):
            if word and len(word.strip()) < 2:
                found.append(f"{locale}/keywords: '{word}' is too short")
    size = len(read(STORE / "review_notes.txt").encode())
    if not 0 < size <= REVIEW_NOTES_BYTES:
        found.append(f"review_notes: {size} bytes, limit {REVIEW_NOTES_BYTES}")
    return found


def pending():
    """What may wait for now but has to be there before submitting."""
    count = read(STORE / "review_notes.txt").count(PLACEHOLDER)
    return [f"review_notes: {count} placeholder(s), notes are not sent"] if count else []


def url_problems():
    found = []
    urls = {metadata(loc, False)[key] for loc in LOCALES for key in URL_FIELDS} - {""}
    for url in sorted(urls):
        request = urllib.request.Request(url, headers={"User-Agent": "link-check"})
        try:
            with urllib.request.urlopen(request, timeout=10):
                print(f"opens  {url}")
        except (urllib.error.URLError, OSError, ValueError) as error:
            found.append(f"{url}: {getattr(error, 'code', 'cannot be opened')}")
    return found


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("command", choices=(
        "check", "plan", "push", "register-bundle-id", "screenshots", "attach",
        "builds", "select-build", "status", "submit"))
    parser.add_argument("target", nargs="?",
                        help="screenshot directory, file to attach or build number")
    parser.add_argument("--yes", action="store_true", help="really write")
    parser.add_argument("--yes-submit", action="store_true",
                        help="submit: really send the version to App Review")
    parser.add_argument("--content-rights", action="store_true",
                        help="plan, push: declare that there is no third-party content")
    parser.add_argument("--with-icloud", action="store_true",
                        help="add the iCloud paragraph to the description")
    parser.add_argument("--offline", action="store_true", help="check: skip the URLs")
    parser.add_argument("--conf", default=os.environ.get("VELOX_ASC_CONF"))
    parser.add_argument("--contact", default=os.environ.get("VELOX_CONTACT_CONF"))
    parser.add_argument("--banned", default=os.environ.get("VELOX_BANNED_WORDS"),
                        help="file with more banned words, one a line")
    parser.add_argument("--key-dir", default=os.environ.get(
        "VELOX_ASC_KEY_DIR", "~/.appstoreconnect/private_keys"))
    args = parser.parse_intermixed_args(argv)  # "--yes DIR" on 3.12 too
    try:
        extra = []
        if args.banned:
            extra = [w for w in Path(args.banned).expanduser().read_text(
                encoding="utf-8").splitlines() if w and not w.startswith("#")]
        writes = ("push", "register-bundle-id", "screenshots", "attach", "select-build")
        if args.command in writes and not args.yes:
            raise Fail(f"{args.command} writes to App Store Connect; add --yes")
        if args.command == "check":
            found = problems(args.with_icloud, extra)
            if not args.offline:
                found += url_problems()
            for line in found:
                print("fail   " + line)
            for line in pending():
                print("before submitting  " + line)
            print(f"{len(found)} problem(s)")
            return 1 if found else 0
        if args.command in ("plan", "push"):
            found = problems(args.with_icloud, extra)
            if found:
                raise Fail("fix these first: " + "; ".join(found))
            contact = conf(args.contact, (
                "FIRST_NAME", "LAST_NAME", "PHONE", "EMAIL", "COPYRIGHT")
            ) if args.contact else None
            sync(Client(args), args.command == "push", args.with_icloud, contact,
                 args.content_rights)
        elif args.command == "register-bundle-id":
            register_bundle_id(Client(args))
        elif args.command == "screenshots":
            if not args.target or not Path(args.target).is_dir():
                raise Fail("give the screenshot directory")
            screenshots(Client(args), Path(args.target))
        elif args.command == "attach":
            if not args.target or not Path(args.target).is_file():
                raise Fail("give the file to attach")
            attach(Client(args), Path(args.target))
        elif args.command == "builds":
            builds(Client(args))
        elif args.command == "select-build":
            select_build(Client(args), args.target)
        elif args.command == "status":
            return status(Client(args))
        else:
            submit(Client(args), args.yes_submit)
    except (Fail, OSError) as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
