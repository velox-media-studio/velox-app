"""Tests store.py against a fake App Store Connect on this computer."""

import base64
import contextlib
import io
import json
import os
import re
import shutil
import struct
import subprocess
import tempfile
import threading
import unittest
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from unittest import mock

import store


class Fake(BaseHTTPRequestHandler):
    items = {}      # id -> resource
    writes = []     # (method, path, body)
    uploads = []    # (path, bytes, authorization)
    tokens = []

    def log_message(self, *args):
        pass

    def page(self, data):
        """Two items of a list at a time, so the tool has to follow the links."""
        path, _, query = self.path.partition("?")
        start = int(dict(urllib.parse.parse_qsl(query)).get("cursor", 0))
        body = {"data": data[start:start + 2], "links": {}}
        if start + 2 < len(data):
            body["links"]["next"] = (f"http://127.0.0.1:{self.server.server_port}"
                                     f"{path}?cursor={start + 2}")
        body["included"] = [i for i in self.items.values()
                            if i["type"] == "appPricePoints"]
        self.reply(body)

    def reply(self, body, code=200):
        raw = json.dumps(body).encode()
        self.send_response(code)
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def children(self, kind, parent):
        return [i for i in self.items.values()
                if i["type"] == kind and i.get("parent") == parent]

    def do_GET(self):
        self.tokens.append(self.headers["Authorization"])
        parts = self.path.split("?")[0].strip("/").split("/")[1:]
        single = {"appAvailabilityV2": "appAvailabilities",
                  "appPriceSchedule": "appPriceSchedules"}
        lists = {"territoryAvailabilities": "territoryAvailabilities",
                 "appPricePoints": "appPricePoints", "manualPrices": "appPrices"}
        if parts == ["territories"]:
            return self.page([i for i in self.items.values()
                              if i["type"] == "territories"])
        if len(parts) == 3 and parts[2] in lists:
            return self.page(self.children(lists[parts[2]], parts[1]))
        if parts[0] == "apps" and len(parts) == 2:
            data = self.items[parts[1]]
        elif len(parts) == 1:
            data = [i for i in self.items.values() if i["type"] == parts[0]]
        elif parts[2] in single:
            found = self.children(single[parts[2]], parts[1])
            data = found[0] if found else None
        elif parts[2] == "build":
            data = self.items.get(self.items[parts[1]].get("build"))
        elif parts[2] == "items":
            data = self.children("reviewSubmissionItems", parts[1])
        elif parts[2] in ("primaryCategory", "secondaryCategory"):
            chosen = self.items[parts[1]].get(parts[2])
            data = {"type": "appCategories", "id": chosen} if chosen else None
        elif parts[2] in ("ageRatingDeclaration", "appStoreReviewDetail"):
            found = self.children(parts[2] + "s", parts[1])
            data = found[0] if found else None
        else:
            data = self.children(parts[2], parts[1])
        self.reply({"data": data})

    def body(self):
        return self.rfile.read(int(self.headers.get("Content-Length", 0)))

    def do_POST(self):
        document = json.loads(self.body())
        data = document["data"]
        self.writes.append(("POST", self.path, data))
        data["id"] = f"new{len(self.writes)}"
        related = list(data.get("relationships", {}).values())
        data["parent"] = related[0]["data"]["id"] if related else None
        data.setdefault("attributes", {})
        if data["type"] == "reviewSubmissions":
            data["attributes"]["state"] = "READY_FOR_REVIEW"
        if data["type"] in ("appScreenshots", "appStoreReviewAttachments"):
            size = data["attributes"]["fileSize"]
            host = f"http://127.0.0.1:{self.server.server_port}"
            data["attributes"]["uploadOperations"] = [
                {"method": "PUT", "url": f"{host}/upload/{n}", "offset": off,
                 "length": min(20, size - off), "requestHeaders": []}
                for n, off in enumerate(range(0, size, 20))]
        if data["type"] == "appStoreVersions":
            data["attributes"]["appStoreState"] = "PREPARE_FOR_SUBMISSION"
        self.items[data["id"]] = data
        for child in document.get("included", []):
            child.update(id=data["id"] + child["id"], parent=data["id"])
            self.items[child["id"]] = child
        self.reply({"data": data}, 201)

    def do_PATCH(self):
        data = json.loads(self.body())["data"]
        self.writes.append(("PATCH", self.path, data))
        if self.path.endswith("/relationships/build"):
            self.items[self.path.split("/")[3]]["build"] = data["id"]
            return self.reply({})
        item = self.items[data["id"]]
        item["attributes"].update(data.get("attributes", {}))
        for name, value in data.get("relationships", {}).items():
            item[name] = value["data"]["id"]
        self.reply({"data": item})

    def do_PUT(self):
        self.uploads.append((self.path, self.body(), self.headers["Authorization"]))
        self.reply({})


class StoreTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.dir = Path(temp.name)
        self.key = self.dir / "AuthKey_TESTKEY.p8"
        subprocess.run(["openssl", "ecparam", "-name", "prime256v1", "-genkey",
                        "-noout", "-out", str(self.key)], check=True, timeout=30)
        (self.dir / "asc.conf").write_text("KEY_ID=TESTKEY\nISSUER_ID=secret-issuer\n")
        (self.dir / "contact.conf").write_text(
            "FIRST_NAME=A\nLAST_NAME=B\nPHONE=+10000000000\n"
            "EMAIL=a@example.com\nCOPYRIGHT=2027 Example\n")
        Fake.items = {
            "app": {"type": "apps", "id": "app",
                    "attributes": {"bundleId": store.BUNDLE_ID}},
            "info": {"type": "appInfos", "id": "info", "parent": "app",
                     "attributes": {"state": "PREPARE_FOR_SUBMISSION"}},
            "age": {"type": "ageRatingDeclarations", "id": "age", "parent": "info",
                    "attributes": {}},
        }
        for code in ("USA", "CHN", "FRA", "JPN", "SGP"):
            Fake.items[code] = {"type": "territories", "id": code, "attributes": {}}
        for number, amount in enumerate(("0.99", "1.99", "0.0")):
            Fake.items[f"point{number}"] = {
                "type": "appPricePoints", "id": f"point{number}", "parent": "app",
                "attributes": {"customerPrice": amount}}
        Fake.writes, Fake.uploads, Fake.tokens = [], [], []
        server = ThreadingHTTPServer(("127.0.0.1", 0), Fake)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        os.environ["VELOX_ASC_API"] = f"http://127.0.0.1:{server.server_port}"
        self.addCleanup(os.environ.pop, "VELOX_ASC_API")

    def run_store(self, *args, contact=True):
        out = io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
            extra = ["--contact", str(self.dir / "contact.conf")] if contact else []
            code = store.main([*args, *extra, "--conf", str(self.dir / "asc.conf"),
                               "--key-dir", str(self.dir)])
        self.assertNotIn("secret-issuer", out.getvalue())
        self.assertNotIn("eyJ", out.getvalue())
        return code, out.getvalue()

    def test_token_is_signed_es256(self):
        token = store.make_token("TESTKEY", "issuer", self.key)
        header, claims, signature = token.split(".")
        pad = lambda s: base64.urlsafe_b64decode(s + "=" * (-len(s) % 4))
        self.assertEqual(json.loads(pad(header))["alg"], "ES256")
        body = json.loads(pad(claims))
        self.assertLessEqual(body["exp"] - body["iat"], 1200)
        raw = pad(signature)
        self.assertEqual(len(raw), 64)
        numbers = b""
        for part in (raw[:32], raw[32:]):
            part = part.lstrip(b"\0")
            part = b"\0" + part if part[0] & 0x80 else part
            numbers += bytes([2, len(part)]) + part
        (self.dir / "sig").write_bytes(bytes([0x30, len(numbers)]) + numbers)
        subprocess.run(["openssl", "ec", "-in", str(self.key), "-pubout", "-out",
                        str(self.dir / "pub")], check=True, timeout=30,
                       capture_output=True)
        subprocess.run(["openssl", "dgst", "-sha256", "-verify", str(self.dir / "pub"),
                        "-signature", str(self.dir / "sig")], check=True, timeout=30,
                       input=f"{header}.{claims}".encode(), capture_output=True)

    def test_plan_writes_nothing_and_push_is_repeatable(self):
        code, out = self.run_store("plan")
        self.assertEqual((code, Fake.writes), (0, []), out)
        code, out = self.run_store("push", "--yes")
        self.assertEqual(code, 0, out)
        kinds = {body["type"] for _, _, body in Fake.writes}
        self.assertEqual(kinds, {"appInfos", "appInfoLocalizations",
                                 "ageRatingDeclarations", "appStoreVersions",
                                 "appStoreVersionLocalizations",
                                 "appStoreReviewDetails", "appAvailabilities",
                                 "appPriceSchedules"})
        self.assertFalse(any("whatsNew" in b["attributes"]
                             for _, _, b in Fake.writes if "attributes" in b))
        Fake.writes.clear()
        code, out = self.run_store("push", "--yes")
        self.assertEqual((code, Fake.writes), (0, []), out)

    def notes(self, text):
        """Points the tool at a copy of the store files with these review notes."""
        copy = self.dir / "store"
        shutil.copytree(store.STORE, copy)
        (copy / "review_notes.txt").write_text(text, encoding="utf-8")
        self.addCleanup(setattr, store, "STORE", store.STORE)
        store.STORE = copy

    def sent(self, kind):
        return [b.get("attributes", {}) for _, _, b in Fake.writes if b["type"] == kind]

    def test_push_without_contact_skips_only_contact_and_copyright(self):
        self.notes("Ready to send.")
        with mock.patch.dict(os.environ):
            os.environ.pop("VELOX_CONTACT_CONF", None)
            code, out = self.run_store("push", "--yes", contact=False)
        self.assertEqual(code, 0, out)
        self.assertIn("skipped: contact details", out)
        self.assertNotIn("copyright", self.sent("appStoreVersions")[0])
        detail = self.sent("appStoreReviewDetails")[0]
        self.assertEqual(detail["notes"], "Ready to send.")
        self.assertFalse([k for k in detail if k.startswith("contact")])
        for kind in ("appStoreVersionLocalizations", "appInfos",
                     "ageRatingDeclarations"):
            self.assertTrue(self.sent(kind), kind)

    def test_notes_with_a_placeholder_are_held_back(self):
        self.notes("Video: [TO BE FILLED IN]")
        code, out = self.run_store("push", "--yes")
        self.assertEqual(code, 0, out)
        self.assertIn("skipped: review notes", out)
        self.assertNotIn("notes", self.sent("appStoreReviewDetails")[0])
        self.assertEqual(store.problems(False), [])
        code, out = self.run_store("check", "--offline")
        self.assertEqual(code, 0, out)
        self.assertIn("before submitting", out)

    def territories(self):
        return {i["relationships"]["territory"]["data"]["id"]: i
                for i in Fake.items.values() if i["type"] == "territoryAvailabilities"}

    def test_sold_everywhere_but_the_excluded_territories_and_free(self):
        self.assertEqual(self.run_store("push", "--yes")[0], 0)
        on = {c: i["attributes"]["available"] for c, i in self.territories().items()}
        self.assertEqual(on, {"USA": True, "JPN": True, "SGP": True,
                              "CHN": False, "FRA": False})
        self.assertTrue(self.sent("appAvailabilities")[0]["availableInNewTerritories"])
        schedule = next(b for _, _, b in Fake.writes if b["type"] == "appPriceSchedules")
        price = next(i for i in Fake.items.values() if i["type"] == "appPrices")
        self.assertEqual(price["relationships"]["appPricePoint"]["data"]["id"], "point2")
        self.assertEqual(schedule["relationships"]["baseTerritory"]["data"]["id"], "USA")

    def test_a_territory_that_differs_is_changed_back(self):
        self.run_store("push", "--yes")
        for code, item in self.territories().items():
            item["attributes"]["available"] = code != "SGP"
        Fake.writes.clear()
        code, out = self.run_store("push", "--yes")
        self.assertEqual(code, 0, out)
        self.assertEqual(sorted(line.split("availability ")[1] for line in out.splitlines()
                                if "availability " in line),
                         ["CHN: off", "FRA: off", "SGP: on"])
        self.assertEqual(len(Fake.writes), 3)

    def test_writes_need_yes(self):
        for command in ("push", "register-bundle-id", "screenshots"):
            self.assertEqual(self.run_store(command)[0], 1)
        self.assertEqual(Fake.writes, [])

    def test_bundle_id_is_registered_once(self):
        for _ in range(2):
            self.assertEqual(self.run_store("register-bundle-id", "--yes")[0], 0)
        self.assertEqual(len(Fake.writes), 1)

    def test_screenshot_is_uploaded_in_parts_without_the_token(self):
        self.run_store("push", "--yes")
        folder = self.dir / "shots" / "en-US"
        folder.mkdir(parents=True)
        png = (b"\x89PNG\r\n\x1a\n" + struct.pack(">I", 13) + b"IHDR"
               + struct.pack(">II", 1320, 2868) + b"x" * 30)
        (folder / "1.png").write_bytes(png)
        Fake.writes.clear()
        code, out = self.run_store("screenshots", "--yes", str(folder.parent))
        self.assertEqual(code, 0, out)
        self.assertEqual(b"".join(u[1] for u in Fake.uploads), png)
        self.assertEqual([u[2] for u in Fake.uploads], [None] * 3)
        self.assertTrue(Fake.writes[-1][2]["attributes"]["uploaded"])

    def ready(self):
        """Everything pushed and uploaded, with one processed build."""
        self.notes("Ready to send.")
        self.assertEqual(self.run_store("push", "--yes", "--content-rights")[0], 0)
        folder = self.dir / "shots"
        for locale in store.LOCALES:
            (folder / locale).mkdir(parents=True)
            for name, size in (("iphone", (1320, 2868)), ("ipad", (2064, 2752))):
                (folder / locale / f"{name}.png").write_bytes(
                    b"\x89PNG\r\n\x1a\n" + struct.pack(">I", 13) + b"IHDR"
                    + struct.pack(">II", *size))
        self.assertEqual(self.run_store("screenshots", "--yes", str(folder))[0], 0)
        (self.dir / "review.mp4").write_bytes(b"v" * 50)
        self.assertEqual(self.run_store(
            "attach", "--yes", str(self.dir / "review.mp4"))[0], 0)
        self.build("b1", "7", "VALID")
        self.assertEqual(self.run_store("select-build", "--yes")[0], 0)

    def build(self, ident, number, state):
        Fake.items[ident] = {"type": "builds", "id": ident, "attributes": {
            "version": number, "processingState": state, "expired": False,
            "usesNonExemptEncryption": False, "uploadedDate": "2027-01-01T00:00:00Z"}}

    def version(self):
        return next(i for i in Fake.items.values() if i["type"] == "appStoreVersions")

    def test_an_existing_version_is_changed_to_automatic_release(self):
        Fake.items["v"] = {"type": "appStoreVersions", "id": "v", "parent": "app",
                           "attributes": {"appStoreState": "PREPARE_FOR_SUBMISSION",
                                          "versionString": "1.0.0",
                                          "releaseType": "MANUAL"}}
        self.assertEqual(self.run_store("push", "--yes", contact=False)[0], 0)
        self.assertEqual(Fake.items["v"]["attributes"]["releaseType"], "AFTER_APPROVAL")

    def test_content_rights_only_with_the_switch_and_once(self):
        self.run_store("push", "--yes")
        self.assertFalse(self.sent("apps"))
        code, out = self.run_store("plan", "--content-rights")
        self.assertIn("content rights", out)
        self.assertFalse(self.sent("apps"))
        self.run_store("push", "--yes", "--content-rights")
        self.run_store("push", "--yes", "--content-rights")
        self.assertEqual(self.sent("apps"),
                         [{"contentRightsDeclaration": "DOES_NOT_USE_THIRD_PARTY_CONTENT"}])

    def test_attachment_is_uploaded_once_without_the_token(self):
        self.run_store("push", "--yes")
        video = self.dir / "review.mp4"
        video.write_bytes(bytes(range(50)))
        Fake.writes.clear()
        self.assertEqual(self.run_store("attach", str(video))[0], 1)  # no --yes
        self.assertEqual(Fake.writes, [])
        code, out = self.run_store("attach", "--yes", str(video))
        self.assertEqual(code, 0, out)
        self.assertEqual(b"".join(u[1] for u in Fake.uploads), video.read_bytes())
        self.assertEqual([u[2] for u in Fake.uploads], [None] * 3)
        self.assertTrue(Fake.writes[-1][2]["attributes"]["uploaded"])
        Fake.writes.clear()
        code, out = self.run_store("attach", "--yes", str(video))
        self.assertEqual((code, Fake.writes), (0, []), out)
        self.assertIn("kept", out)

    def test_only_a_processed_build_is_chosen(self):
        self.run_store("push", "--yes")
        self.assertIn("no build", self.run_store("builds")[1])
        self.build("b2", "8", "PROCESSING")
        Fake.writes.clear()
        code, out = self.run_store("select-build", "--yes")
        self.assertEqual((code, Fake.writes), (1, []), out)
        self.assertIn("PROCESSING", out)
        self.build("b1", "7", "VALID")
        self.assertEqual(self.run_store("select-build")[0], 1)  # no --yes
        self.assertEqual(self.run_store("select-build", "--yes", "8")[0], 1)
        self.assertEqual(self.run_store("select-build", "--yes")[0], 0)
        self.assertEqual(self.version()["build"], "b1")
        Fake.writes.clear()
        self.assertIn("kept", self.run_store("select-build", "--yes")[1])
        self.assertEqual(Fake.writes, [])

    def test_status_lists_what_is_missing(self):
        code, out = self.run_store("status")
        self.assertEqual(code, 1, out)
        self.assertIn("no editable version", out)
        self.assertIn("content rights", out)
        self.run_store("push", "--yes")
        code, out = self.run_store("status")
        for text in ("no build is chosen", "en-US: no iPhone screenshots",
                     "zh-Hans: no iPad screenshots", "no attachment"):
            self.assertIn(text, out)
        self.assertEqual(self.sent("reviewSubmissions"), [])

    def test_nothing_is_missing_after_every_step(self):
        self.ready()
        Fake.writes.clear()
        code, out = self.run_store("status")
        self.assertEqual((code, Fake.writes), (0, []), out)
        self.assertIn("by hand", out)

    def test_other_languages_need_no_screenshots(self):
        self.ready()
        with mock.patch.object(store, "SCREENSHOT_LOCALES", ("en-US",)):
            for item in list(Fake.items.values()):
                if (item["type"] == "appStoreVersionLocalizations"
                        and item["attributes"]["locale"] == "zh-Hans"):
                    for key, shots in list(Fake.items.items()):
                        if (shots["type"] == "appScreenshotSets"
                                and shots["parent"] == item["id"]):
                            del Fake.items[key]
            code, out = self.run_store("status")
        self.assertEqual(code, 0, out)
        code, out = self.run_store("status")
        self.assertIn("zh-Hans: no iPad screenshots", out)
        self.assertEqual(store.SCREENSHOT_LOCALES, ("en-US", "zh-Hans"))

    def test_submit_needs_its_own_switch(self):
        self.ready()
        Fake.writes.clear()
        for extra in ((), ("--yes",)):
            code, out = self.run_store("submit", *extra)
            self.assertEqual((code, Fake.writes), (0, []), out)
            self.assertIn("would  submit it for review", out)
        code, out = self.run_store("submit", "--yes-submit")
        self.assertEqual(code, 0, out)
        self.assertEqual([(m, b["type"]) for m, _, b in Fake.writes],
                         [("POST", "reviewSubmissions"),
                          ("POST", "reviewSubmissionItems"),
                          ("PATCH", "reviewSubmissions")])
        self.assertEqual(Fake.writes[-1][2]["attributes"], {"submitted": True})

    def test_submit_goes_on_from_a_draft(self):
        self.ready()
        self.assertEqual(self.run_store("submit", "--yes-submit")[0], 0)
        draft = next(i for i in Fake.items.values() if i["type"] == "reviewSubmissions")
        Fake.writes.clear()
        code, out = self.run_store("submit", "--yes-submit")
        self.assertEqual((code, [m for m, _, _ in Fake.writes]), (0, ["PATCH"]), out)
        draft["attributes"]["state"] = "IN_REVIEW"
        Fake.writes.clear()
        code, out = self.run_store("submit", "--yes-submit")
        self.assertEqual((code, Fake.writes), (1, []), out)

    def test_submit_refuses_while_something_is_missing(self):
        self.run_store("push", "--yes")
        Fake.writes.clear()
        code, out = self.run_store("submit", "--yes-submit")
        self.assertEqual((code, Fake.writes), (1, []), out)

    def test_token_only_goes_to_apple_or_this_computer(self):
        os.environ["VELOX_ASC_API"] = "https://example.com"
        self.assertEqual(self.run_store("plan")[0], 1)

    def test_check_finds_long_and_banned_text(self):
        self.assertEqual(store.problems(False), [])
        self.assertEqual(store.problems(True), [])
        self.assertTrue(store.problems(False, ["SMB"]))

    def test_every_app_language_has_store_texts(self):
        folders = {p.name for p in (store.STORE / "metadata").iterdir() if p.is_dir()}
        self.assertEqual(folders, set(store.LOCALES))

    def test_banned_words_are_found_in_each_language(self):
        def found(text):
            return any(re.search(p, text, re.I) for p in store.BANNED)
        for text in ("最佳", "免費", "無料", "ナンバーワン", "무료", "최고", "Die beste App",
                     "kostenlos", "gratuit", "le meilleur", "il migliore", "grátis",
                     "o melhor", "el mejor", "número uno", "Лучший", "бесплатно"):
            self.assertTrue(found(text), text)
        for text in ("HDR video", "La première version.", "La primera versión.",
                     "최대 4K", "Bestimmte Dateien", "две сцены"):
            self.assertFalse(found(text), text)


if __name__ == "__main__":
    unittest.main()
