<!-- Title in English: type(scope): summary, for example "fix(client): keep the playlist position after a reconnection" (CONTRIBUTING.md). -->

## What changes

<!-- For people who use the server or the studio app. Before, after. Link the issue: "Fixes #123". -->

## How it was checked

<!-- Tests added, manual test. A screenshot if the interface changes. -->

## Checklist

- [ ] `dotnet format whitespace RadioPlayout.sln` and the tests of the affected project pass
- [ ] a test covers the change
- [ ] if users see a difference: the documentation (`X.md` in English and `X.fr.md` in French) and the "Unreleased" section of both changelogs are up to date
- [ ] no real station name, address or person, no secret
- [ ] API or database changed: an older studio app still works, the migration is added and not modified
