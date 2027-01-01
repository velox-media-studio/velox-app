#!/usr/bin/env python3
"""Writes the export options for a release upload, signed by hand.

    export-options.py --conf asc.conf --team ID --out ExportOptions.plist

Takes the Apple Distribution identity of this Mac and the App Store profile
"Velox App Store" for it. The profile is made in the developer account if it
is not there yet, and installed on this Mac. Run by release-ios.sh upload.
"""
import argparse
import base64
import hashlib
import importlib.util
import pathlib
import plistlib
import subprocess
import sys

NAME = "Velox App Store"
PROFILES = pathlib.Path.home() / "Library/Developer/Xcode/UserData/Provisioning Profiles"


def load_store():
    path = pathlib.Path(__file__).with_name("store.py")
    spec = importlib.util.spec_from_file_location("store", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def local_identities():
    """SHA-1 of every valid Apple Distribution identity in the keychain."""
    found = subprocess.check_output(
        ["security", "find-identity", "-v", "-p", "codesigning"], text=True, timeout=30)
    return [line.split()[1] for line in found.splitlines() if '"Apple Distribution:' in line]


def certificate_hash(certificate):
    content = base64.b64decode(certificate["attributes"]["certificateContent"])
    return hashlib.sha1(content).hexdigest().upper()


def profile_for(store, client, identities):
    """The profile and the identity it was made for."""
    certificates = client.get("/v1/certificates", limit=200) or []
    mine = {c["id"]: certificate_hash(c) for c in certificates
            if certificate_hash(c) in identities}
    if not mine:
        raise store.Fail("no Apple Distribution identity of this account is on this Mac")
    for profile in client.get("/v1/profiles", **{"filter[name]": NAME}) or []:
        attributes = profile["attributes"]
        if attributes["name"] != NAME or attributes["profileState"] != "ACTIVE":
            continue
        for certificate in client.get(f"/v1/profiles/{profile['id']}/certificates") or []:
            if certificate["id"] in mine:
                return profile, mine[certificate["id"]]
        raise store.Fail(f'the profile "{NAME}" is for a certificate this Mac does not have')
    bundles = client.get("/v1/bundleIds", **{"filter[identifier]": store.BUNDLE_ID}) or []
    bundle = next((b["id"] for b in bundles
                   if b["attributes"]["identifier"] == store.BUNDLE_ID), None)
    if not bundle:
        raise store.Fail("the bundle ID is not registered")
    certificate, identity = next(iter(mine.items()))
    body = store.resource("profiles", {"name": NAME, "profileType": "IOS_APP_STORE"},
                          bundleId=("bundleIds", bundle))
    body["data"]["relationships"]["certificates"] = {
        "data": [{"type": "certificates", "id": certificate}]}
    print(f'making the App Store profile "{NAME}"')
    return client.call("POST", "/v1/profiles", body)["data"], identity


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--conf", required=True, help="file with KEY_ID and ISSUER_ID")
    parser.add_argument("--team", required=True)
    parser.add_argument("--out", required=True)
    args = parser.parse_args(argv)
    store = load_store()
    try:
        client = store.Client(argparse.Namespace(
            conf=args.conf, key_dir="~/.appstoreconnect/private_keys"))
        profile, identity = profile_for(store, client, local_identities())
    except store.Fail as error:
        print(error, file=sys.stderr)
        return 1
    uuid = profile["attributes"]["uuid"]
    PROFILES.mkdir(parents=True, exist_ok=True)
    (PROFILES / f"{uuid}.mobileprovision").write_bytes(
        base64.b64decode(profile["attributes"]["profileContent"]))
    options = {
        "method": "app-store-connect",
        "destination": "upload",
        "signingStyle": "manual",
        "teamID": args.team,
        "signingCertificate": identity,
        "provisioningProfiles": {store.BUNDLE_ID: uuid},
        "uploadSymbols": True,
        "manageAppVersionAndBuildNumber": False,
    }
    with open(args.out, "wb") as file:
        plistlib.dump(options, file)
    return 0


if __name__ == "__main__":
    sys.exit(main())
