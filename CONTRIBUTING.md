# Contributing to Radio Playout

**English** · [Français](CONTRIBUTING.fr.md)

Thank you for your help. A well-described bug, a corrected documentation page or feedback from the air count as much as code. Discussions are in French or English, in line
with the [code of conduct](CODE_OF_CONDUCT.md).

## Reporting a bug, suggesting an idea

Search the [existing issues](https://github.com/futurmedias-org/RadioPlayout/issues) first, then open one: the form asks for what is needed. Remove passwords, addresses and
people's names from any logs you attach. A security vulnerability never goes in an issue: see [SECURITY.md](SECURITY.md).

## Proposing a change

For a simple fix, open a pull request directly. For a new feature or a change of behavior, open an issue first: this avoids writing code that cannot be taken in.

The code to change is the Rust version, in [`rust/`](rust/README.md). The C# version (`src/`, `tests/`) no longer changes and is no longer checked by the CI.

1. Create a fork, then a branch from `main`.
2. Set up your machine and run the project: [Development](docs/developpement.md).
3. Make one change per pull request, with the tests that prove it.
4. Check before sending:

   ```bash
   cd rust
   cargo fmt --check
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test -p <the affected crate>
   ```

5. Open the pull request against `main`, with a title in English following the convention below.

### Pull request titles

In English, in the [Conventional Commits](https://www.conventionalcommits.org/) format: `type(scope): summary`. The title becomes the commit message on `main`.

- **type**: `feat` (new feature), `fix` (bug fix), `perf`, `refactor`, `docs`, `test`, `build`, `ci`, `chore`. A `!` before the colon announces a breaking change:
  `feat(api)!: …`.
- **scope**, optional: `client`, `server`, `audio`, `api`, `db`, `rust`, `deploy`, `deps`.
- **summary**: the effect, in the imperative, with no capital letter and no final period.

| Example | |
|---|---|
| `fix(client): keep the playlist position after a reconnection` | studio app fix |
| `feat(server): export airchecks to S3` | server feature |
| `ci: build the Rust packages on every pull request` | checks |

Branches use the same vocabulary: `fix/playlist-position`. The names of CI workflows, jobs and steps are also in English.

The CI builds and tests what your change affects. The **CI** check must be green and a maintainer must review before the merge. The commits of a pull request are squashed into
one.

## What is expected of the code

The conventions are in [Development](docs/developpement.md#conventions). The rules that matter most:

- **The air never stops.** An error is logged and worked around; it does not reach the sound. Nothing allocates, locks or reads a file in the audio thread.
- **Older studio apps keep working.** The API contract only changes by additions; a published migration is never edited.
- **The product is generic.** No real station, person, address or server name, including in tests.
- **No secrets in the repository.** The CI checks this.
- **A decision that commits the future** is written in an [ADR](docs/adr/README.md).
- **A new dependency** is justified in the pull request, has a license compatible with AGPL-3.0 and is added to [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).

A user-visible change is added to the "Unreleased" section of the [changelog](CHANGELOG.md), in both languages.

**Documentation** is written in English (`page.md`), with a French version next to it (`page.fr.md`). Update both; if you only know one of the two languages, say so in the
pull request and a maintainer will complete the other.

## License of contributions

By proposing a change, you agree that it is published under the [project license](LICENSE), AGPL-3.0 or later, and you state that you have the right to do so. You keep
your copyright; there is no agreement to sign.
