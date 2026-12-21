# Rotating the update signing key

How to replace the key that signs Kōrero's updates without cutting off anyone who already has the app. Review it every year (Kyt Security Standard AS-63). Last written: 22 December 2026. **It has not been rehearsed yet**: do the rehearsal below before the first real rotation.

This repository is public. Never write here where the private key or its password is kept.

## The key today

| Item         | Value                                                                                       |
| ------------ | ------------------------------------------------------------------------------------------- |
| Type         | minisign (Ed25519), made with `tauri signer generate`                                       |
| Key ID       | `D7F0D690517FF1D1`                                                                          |
| Public half  | `plugins.updater.pubkey` in `src-tauri/tauri.conf.json`, built into every installed copy    |
| Private half | On the release computer, with a password. Releases are signed there, not in CI              |
| Used by      | `tauri build`, through `TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` |

This key is separate from Windows code signing, which Kōrero doesn't have yet (backlog N-04).

## Why it takes two releases

An installed copy trusts only the one key built into it. If a release is signed with a new key, every older copy refuses it and stops updating for good.

So a **bridge release** comes first. It is signed with the **old** key, so everyone can install it, and it carries the **new** public key, so it trusts what comes next.

Old copies must always find the bridge first, even a year later. They read `latest.json` from the newest release. So the bridge also moves to a new file name, and `latest.json` keeps pointing at the bridge from then on:

| Installed copy        | Reads            | Is offered                                  |
| --------------------- | ---------------- | ------------------------------------------- |
| Older than the bridge | `latest.json`    | The bridge, signed with the old key         |
| The bridge or newer   | `latest-k2.json` | The newest release, signed with the new key |

An older copy therefore updates twice: to the bridge, then to the newest release. The next rotation uses `latest-k3.json` in the same way.

## When to rotate

- **Straight away** if the private key or its password may have been seen by anyone else, or the release computer is lost or compromised. Follow "If the key has leaked".
- **Planned** when the release computer is retired, someone with access leaves, or Tauri supports a stronger signature type.

Age alone is not a reason. The yearly review checks that the backup copy still opens and that this page is still true.

## Planned rotation

1. **Make the new key** on the release computer, outside the repository, with a strong password:

   ```powershell
   bun run tauri signer generate -w <private folder>\korero-update-k2.key
   ```

2. **Save the key file and password** in the password manager. Then prove the saved copy works: take it back out into an empty folder, sign any file with it (`bun run tauri signer sign`), and delete the folder. Don't continue on an untested copy.
3. **Build the bridge release.** In `src-tauri/tauri.conf.json`, set `pubkey` to the new public key and change the endpoint's file name to `latest-k2.json`. Keep the **old** private key in the two signing variables. Tauri warns that the secret key "does not match the public key"; for this one build, that is expected.
4. **Check it before publishing.** The signature's key ID must be the old one and the `pubkey` in the config must be the new one (see "Read a key ID").
5. **Publish the bridge** with two update files that both describe the bridge: `latest.json` and `latest-k2.json`.
6. **Test on a computer running the previous release:** it must update itself to the bridge.
7. **Switch the signing variables to the new key** and publish the next release. Upload both files again:
   - `latest-k2.json` describes the new release.
   - `latest.json` is the bridge's file, **copied unchanged**.
8. **Test both paths:** a copy on the bridge updates to the new release, and a copy older than the bridge gets there in two steps.
9. **On every later release,** upload both files. If `latest.json` is missing, older copies get "not found" and stop updating. If it describes a newer release, they refuse the signature. The release script should refuse to publish in either case.
10. **Retire the old key.** Remove it from the release computer. Keep the password manager copy, marked retired, until the first bridge-to-new update has been seen to work, then delete it. The bridge is already signed and doesn't need the key again.

Never delete the bridge release or its installer: older copies download it.

## If the key has leaked

A stolen key is not enough to push an update. The attacker must also change the files on this repository's releases, because the app reads only that address over HTTPS. So:

1. **Secure GitHub first.** Sign out other sessions, check two-factor sign-in, and revoke tokens and deploy keys. Check that every recent release's files match its `SHA256SUMS.txt` and the copies on the release computer.
2. **Do the planned rotation the same day,** on a computer you trust. Copies older than the bridge still trust the leaked key until they update.
3. **Tell people** through a GitHub security advisory: which versions are affected, and to update or download the newest installer.
4. Kōrero doesn't yet refuse a signed update that is older than itself (backlog B-158-04), so an attacker with the key and the releases could also offer an old, weaker version.

## If the key or its password is lost

There is no bridge without the old key. Existing copies can't update themselves again.

1. Make a new key (steps 1 and 2 above) and publish a release that carries it, signed with it, using `latest-k2.json`.
2. **Remove `latest.json` from that release.** Older copies would refuse the new signature anyway.
3. Ask people to download and run the installer themselves. The app's update notice still works, because it reads GitHub's list of releases and doesn't use the key. Automatic and one-click updates will fail for them until they reinstall.

## Rehearsal

Do this once before the first real rotation, with two throwaway keys and a private test repository as the endpoint. Never use the real key.

1. Build version A with key 1, reading `latest.json`.
2. Build bridge B: signed with key 1, carrying key 2, reading `latest-k2.json`.
3. Build version C, signed with key 2.
4. Check that A goes to B and then C, and that A **refuses** C when `latest.json` points straight at it. The refusal is the proof that signatures are being checked.

Record the date and result at the top of this page.

## Read a key ID

This prints the key the source trusts and the key that signed the published release. They match, except for a bridge release.

```python
import base64, json, urllib.request

def key_id(text):  # a base64 minisign public key or signature
    raw = base64.b64decode(base64.b64decode(text).decode().splitlines()[1])
    return raw[2:10][::-1].hex().upper().lstrip("0")

updater = json.load(open("src-tauri/tauri.conf.json", encoding="utf-8"))["plugins"]["updater"]
latest = json.load(urllib.request.urlopen(updater["endpoints"][0]))
print("app trusts:", key_id(updater["pubkey"]))
print("signed by: ", key_id(latest["platforms"]["windows-x86_64"]["signature"]), latest["version"])
```

## What this was checked against

Read in the source on 22 December 2026: `tauri-plugin-updater` 2.12.0 (one public key; the signature is checked on download) and `tauri-cli` 2.11.5 (signs with a non-matching key and only warns). Read both again after a major Tauri upgrade.
