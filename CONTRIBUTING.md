# Contributing to QuietDB

Thanks for helping improve QuietDB. Small, focused changes are easiest to review.

## Before you start

- Search existing issues and discussions for related work.
- For a substantial change, open an issue first so the scope can be agreed.
- Do not include passwords, access tokens, private connection details or real customer data in an issue, pull request or test fixture. Report vulnerabilities privately as described in [SECURITY.md](SECURITY.md).

## Local setup

QuietDB uses the tool versions in `mise.toml`. Install Rust, Node and dependencies with:

```sh
make setup
```

## Checks

Run the project checks before opening a pull request:

```sh
make lint
make test
```

Driver integration tests use disposable PostgreSQL, MySQL and CockroachDB containers:

```sh
make test-db
```

They require Docker. Do not run them against a production or personal database.

## Pull requests

Explain the user-facing problem, the change, and how you tested it. Keep unrelated refactors separate. Add or update tests for changed behavior and update documentation when commands, settings or behavior change. Keep the CI checks green and respond to review comments.

The maintainer reviews every pull request, and `main` accepts a change only after the maintainer's approving review. Reviews are by hand, so allow some days for a reply.

## Community standards

Participation follows the [Code of Conduct](CODE_OF_CONDUCT.md).
