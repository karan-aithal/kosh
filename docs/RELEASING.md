# Making a release

GitHub does the work, the owner decides: nothing is public before the last step.

1. Set the new `version` in `Cargo.toml` and run `cargo check` so that `Cargo.lock` follows. Put the version and the date above its part of `CHANGES.md`, and as `<releases><release version="0.1.0" date="2027-01-31"/></releases>` into the `.metainfo.xml` in `packaging`, after `<content_rating>`. Commit, and upload to `main`.
2. On GitHub, under **Actions**, **release**, press **Run workflow**. This tries everything out, without signing or making a release. Wait until it is green.
3. Make the tag and upload it. It has to be the version with a `v` in front:

   ```sh
   git tag v0.1.0
   git push origin v0.1.0
   ```

4. If the job **draft** waits for approval, look at the other jobs, then approve it.
5. Under **Releases** there is now a draft. Install its package on a computer or virtual machine that is not your own, and try it.
6. Copy the part of `CHANGES.md` into the draft. For a trial tick **Set as a pre-release**. Press **Publish release**.

If something is wrong before step 6: delete the draft and the tag, repair, and begin again. After step 6 never change a release. Make a new version.

## What is checked

- The tag is the version in `Cargo.toml`, and the commit is on `main`.
- No library is younger than 14 days or was withdrawn (`packaging/ages.py`).
- All the tests that run at each change.
- Two computers build the package, each in a clean Ubuntu 22.04. The results have to be the same bit for bit. If not, the job **compare** shows what differs. The usual reason is that Ubuntu renewed a tool between the two; `built-with.txt` tells, and then it helps to run it again.

## What is in a release

| File | What |
|---|---|
| `kosh_VERSION_amd64.deb` | the package |
| `kosh_VERSION.cdx.json` | the libraries built in (SBOM, CycloneDX) |
| `kosh_VERSION_built-with.txt` | the tools it was built with |
| `SHA256SUMS` | checksums of these three |
| `kosh_VERSION.sigstore.json` | the signature of all of them |

There is no secret key that could be lost or stolen. GitHub signs with a key that exists for minutes, and writes into a public log that this repository, this workflow and this commit made the files.

## Checking a download

In the folder with the files, `sha256sum -c SHA256SUMS` finds a damaged download. Whether the files really are from here, the [program of GitHub](https://cli.github.com) tells, version 2.49 or newer (the one in Ubuntu 22.04 is too old):

```sh
gh attestation verify kosh_VERSION_amd64.deb --repo karan-aithal/kosh
```

## Building the same package yourself

With docker: `git checkout vVERSION`, then `packaging/build-deb.sh`. It has the same checksum as long as Ubuntu's tools are those in `built-with.txt`.
