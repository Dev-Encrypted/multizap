# Update signatures

MultiZap verifies `checksums.txt.sig`, a raw 64-byte Ed25519 signature over the
exact bytes of `checksums.txt`, before parsing checksums or downloading a package.
The trusted 32-byte public key is embedded from `assets/update-public-key.hex`
as the `publisher_key` of MultiZap's configuration (with the
`additional_publisher_keys` described under key rotation) for
[fastframe-update](https://github.com/crmne/fastframe/tree/main/crates/fastframe-update),
which performs the verification.
Missing, truncated, or invalid signatures fail closed. There is no unsigned
fallback, runtime key override, or key fetched from the release being verified.
Exact filenames bind each signed checksum to its version and platform.

The `publish` job of `release.yml` runs in a GitHub environment named
`release-signing`, and that environment does not exist yet: the repository
owner has to create it, before the first release, under Settings, Environments.
GitHub creates a missing environment the first time a job names it, with no
protection at all, so create it with its rules instead of letting a release do
it. It needs:

- A deployment tag policy: selected tags only, `v*`, so a branch or any other
  tag can never read the secret.
- A required reviewer, the owner, so each release waits for approval. Approve
  the candidate's exact commit and build results before allowing that job to
  run. Do not bypass the approval gate.
- The secret `MULTIZAP_UPDATE_SIGNING_KEY` (an Ed25519 PKCS#8 PEM private key)
  stored as a secret of this environment, not as a repository secret, so that
  only the final signing and publishing job can read it, never PR builds or
  compilation.

The Apple credentials (the six `APPLE_*` secrets, see
[PACKAGING.md](../PACKAGING.md)) belong in an environment of their own, such as
`apple-signing`, with the same `v*` tag policy and a reviewer, and never in the
same one as the update key: whoever can notarize an app is not thereby able to
sign updates. Today they are read as repository secrets, and only by two steps
of the `macos` job; to use an environment, add `environment: apple-signing` to
that job and move the secrets there.

The key reaches one step only, and that step runs only code from this
repository: `.github/scripts/sign-release.rb` (Ruby's standard library, no
gems) generates the manifest, checks that the secret matches the embedded
public key (`assets/update-public-key.hex`), checks the artifact hashes, signs
the checksums, and verifies its output. It follows the format of ZapFast's
shared `sign-release` action (`checksums.txt` lines of `<sha256>  <name>`, and
`checksums.txt.sig`, the raw 64-byte Ed25519 signature over its exact bytes),
which is what fastframe-update checks, but no code outside this repository
ever sees the key. The key is read in-process and removed from the
environment; no temporary private-key file is created. Never enable shell
tracing in this step or print the signing secret. To sign with the next key
during a rotation, pass `assets/update-public-key-next.hex` to the script
instead: the updater already trusts both. Attestation still uses the shared
machinery, which never receives the key.

Build jobs also publish GitHub artifact attestations. These identify the
repository, workflow and commit that built each file; they do not replace the
updater's publisher-signature check or prove the source is safe. Consumers can
run `gh attestation verify FILE -R Dev-Encrypted/multizap`. See
[GitHub's attestation documentation](https://docs.github.com/en/actions/how-tos/secure-your-work/use-artifact-attestations/use-artifact-attestations).

## Apple signing is one-way

This rule starts with the first macOS release signed with a Developer ID, and
it cannot be undone for the installs that release reaches.

Before it installs an update, fastframe-update's macOS code (`validate` in
`crates/fastframe-update/src/macos.rs`, at the revision `Cargo.lock` pins) reads
the installed app's `TeamIdentifier` from `codesign --display --verbose=4`. An
app signed ad hoc has none (`TeamIdentifier=not set`), and then the updater
checks nothing about the team. When the installed app does have a team, the
update must carry exactly the same one, or it is refused with "The update was
signed by a different publisher", and it must also pass Gatekeeper
(`spctl --assess`). An ad-hoc update has no team, so it counts as a different
publisher.

So once a MultiZap release has been published with Developer ID:

- Never publish another release, stable or prerelease, with only the ad-hoc
  signature. Every install of a signed release would refuse it, and the app has
  no way to recover on its own: those users would have to download the DMG by
  hand.
- Never change the Apple team (a new Developer account, a transferred app, a
  renamed organisation that gets a new Team ID) without the same plan: the old
  team's installs refuse the new team's update. A change of team is a manual
  reinstall for everyone.
- Keep the six `APPLE_*` secrets, and the certificate behind them, working for
  every later release. A Developer ID certificate that expires or is revoked
  must be renewed under the same team before the next tag.
- The reverse is allowed: an install that is ad hoc accepts a signed update,
  whatever the team, which is how the first signed release reaches the
  installs made before it.

To enforce this, the `macos` job of `release.yml` reads the repository variable
`MACOS_SIGNED_RELEASES`. The owner sets it to `true` (Settings, Secrets and
variables, Actions, Variables) when the first signed release is published. From
then on a tag with none of the `APPLE_*` secrets fails the job's first step,
before anything builds, instead of shipping an ad-hoc DMG. Setting only some of
them already fails, as before. The variable is a guard, not the rule: it only
works if the owner turns it on, and unsetting it to get an unsigned release out
defeats it.

## Key custody and rotation

Keep a protected backup of the private key outside the checkout, and back it up
in a password manager or encrypted storage. GitHub does not permit retrieving
an uploaded secret. Never commit a private key, including a retired one.

The app trusts more than one key: the main key, `assets/update-public-key.hex`
(`publisher_key` in `src/updates.rs`), and each key listed in
`additional_publisher_keys`, today the next release key in
`assets/update-public-key-next.hex`, whose private half is backed up outside
GitHub. A release signed by either is accepted. To rotate without stranding
anyone, first ship a release that already lists the new key in
`additional_publisher_keys` while still signing with the old one; only once
installs carry that release, sign with the new key (the `public-key:` input of
the signing step in `release.yml` must name it), then make it the main key in a
later release and list a fresh next key. Retain old-key signatures while older
clients migrate. Do not simply replace the secret: already-installed clients
only trust the keys embedded in their binary.

If the key is lost or compromised, stop publishing automatic updates, revoke
the environment secret, investigate the affected builds, and publish an
independently verified manual installer with a new key. Old clients cannot
safely discover a replacement trust root from unsigned release metadata.

The initial signature-enforcing version must itself be obtained through a
trusted installation. Older clients that only checked hashes do not gain
signature protection until upgraded. This is separate from Apple notarization
and Windows Authenticode. CI-held signing also remains dependent on GitHub and
the protected workflow, unlike a genuinely offline signing authority.
