# Publishing a release

**English** · [Français](publication.fr.md)

For maintainers. The server, the studio app, the image and the chart share the same number, `X.Y.Z`.

## Choosing the number

- **Patch** (`Z`): fixes only.
- **Minor** (`Y`): new features. While the project is at 0.x, a breaking change goes here too, announced at the top of the notes.
- The number never goes down: it is what the studio apps' automatic update compares.

## Publishing the C# version

The CI no longer checks the C# code. Run its tests by hand first: `dotnet test RadioPlayout.sln`.

1. In a pull request, set `X.Y.Z` in `Directory.Build.props` and in `deploy/helm/radio-server/Chart.yaml`, and date the section of the
   [changelog](../CHANGELOG.md).
2. Optional: run the **Release** workflow by hand on the branch. It builds everything without publishing anything.
3. Once the pull request is merged and the CI of `main` is green, push the tag:

   ```bash
   git switch main && git pull
   git tag -a vX.Y.Z -m "Radio Playout X.Y.Z"
   git push origin vX.Y.Z
   ```

The workflow refuses a tag that is not on `main`. If it fails for lack of a macOS machine ("job not acquired"), rerun the failed jobs. It produces:

| What | Where |
|---|---|
| Server image (amd64, arm64) | `ghcr.io/futurmedias-org/radio-server:X.Y.Z`, `X.Y` and `latest` |
| Helm chart | `oci://ghcr.io/futurmedias-org/charts/radio-server`, version `X.Y.Z` |
| Windows and macOS studio app, update feed, `SHA256SUMS` | the [GitHub release](https://github.com/futurmedias-org/RadioPlayout/releases) |

At the very first release, make the two packages `radio-server` and `charts/radio-server` public in the GitHub organization settings: they are created private.

Servers that follow the project's releases ([setting](guide/administration/publication-poste.md#follow-the-projects-releases)) pick up the studio app by themselves;
no server is updated on its own.

## Rust version

The **Rust packages** workflow builds and tries out the server image (amd64, arm64) and the Windows and macOS studio apps of the Rust version. It publishes nothing: run by hand,
it keeps the packages for 90 days in the run's artifacts. The number is the one in `rust/Cargo.toml` (`tools/rust-version.sh`); a `-rc.N` suffix announces a trial
version.

```bash
gh workflow run rust-packages.yml
gunzip -c radio-server-rust-X.Y.Z-amd64.tar.gz | docker load     # the downloaded image
```

## Signing

The published packages are not signed by a recognized publisher: Windows and macOS warn at first launch. To sign them, `tools/package-macos.sh` and
`tools/pack-installer.sh` read the `RADIO_MAC_*` variables and `RADIO_WIN_SIGN_TEMPLATE` described in their header; they still need to be supplied to the workflow through
repository secrets.

The origin of each file can still be verified: `gh attestation verify <file> --repo futurmedias-org/RadioPlayout`.
