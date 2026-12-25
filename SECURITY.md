# Security

## Reporting a problem

Please do not open a public issue. Use
[Report a vulnerability](https://github.com/CyberKird/network-doctor/security/advisories/new)
instead; only the maintainer sees it. Say which version you use and how to reproduce the problem.

This is a project of one person in spare time. Expect a first answer within a week.

Only the latest version gets fixes.

## Where to look

- **Administrator rights.** The app runs without them. A repair starts the same program again,
  elevated, with one task to do (`crates/nd-core/src/repair.rs`). Anything that gets another task
  in there is a serious bug.
- **Updates.** `latest.yml` and the installer come over HTTPS from the GitHub release, and the
  installer is started only if its SHA-512 matches (`crates/nd-core/src/update.rs`). The files are
  not signed. Somebody who controls the GitHub account could replace both.
- **Router password.** Encrypted with DPAPI for the current user (`crates/nd-core/src/secret.rs`).
  Programs that run as the same user can decrypt it, like any password kept this way. While it is
  copied, other programs can read the clipboard.
- **Answers from the network.** DNS, ping and HTTP replies are parsed from untrusted sources.

## Checking a download

`SHA256SUMS.txt` is in every release, and
`gh attestation verify <file> --repo CyberKird/network-doctor` shows which commit it was built from.
