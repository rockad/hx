# AGENTS.md

## Commits

Every commit follows [Conventional Commits](https://www.conventionalcommits.org): `type(scope): summary`.

- Types: `feat`, `fix`, `docs`, `refactor`, `perf`, `test`, `style`, `build`, `ci`, `chore`, `revert`.
- Mark a breaking change with `!` after the type or scope, or with a `BREAKING CHANGE:` footer.
- One logical change per commit. `CHANGELOG.md` is generated from these messages, so write the summary for a reader of the changelog.

## Versioning

Releases follow [Semantic Versioning](https://semver.org), derived from the commits since the last tag:

- `fix` and other non-feature changes: patch.
- `feat`: minor.
- Breaking change: major. While the version is `0.x`, a breaking change bumps the minor.

## Release

1. `make bump` and press Enter to accept the version `git cliff` derives.
2. `git cliff --tag vX.Y.Z -o CHANGELOG.md`. Do not edit the changelog by hand.
3. Commit `Cargo.toml`, `Cargo.lock` and `CHANGELOG.md` as `chore(release): bump version to X.Y.Z`.
4. `make release` runs the tests and creates the annotated tag.
5. `git push origin main vX.Y.Z`. The tag starts the Release workflow.
6. `make install`, then check `hx --version`.
