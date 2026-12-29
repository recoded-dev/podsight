# Contributing

Thanks for helping. Bug reports, ideas, docs and code are all welcome.

## Before you start

- **Small fixes:** open a pull request directly.
- **New features:** open an issue first, so we can agree on the approach. Check [what is in scope](docs/PRODUCT.md) and the [roadmap](docs/ROADMAP.md).

## Set up

Follow the [README](README.md#run-it-from-source). To get a safe cluster to work with, install Docker and [kind](https://kind.sigs.k8s.io), then run:

```sh
kind create cluster --name dev
```

This adds a `kind-dev` context. Please don't develop against a cluster you care about.

## Make a change

1. Create a branch from `main`.
2. Read [the architecture](docs/ARCHITECTURE.md) if you touch async code or cross the crate boundary.
3. Add tests. They run without a cluster.
4. Run the checks that CI runs:

   ```sh
   cargo fmt --all
   cargo clippy --workspace --all-targets --locked -- -D warnings
   cargo test --workspace --locked
   ```

5. Add a line to `CHANGELOG.md` if users will notice the change.
6. Open a pull request. Use a [Conventional Commits](https://www.conventionalcommits.org) title such as `feat: show pod events`, because it becomes the commit message.

## AI-assisted contributions

These are fine, and this project uses them itself. You are responsible for what you submit: understand it, test it, and be ready to explain it. `CLAUDE.md` has the rules for coding agents.

## License

By contributing, you agree that your work is licensed under [Apache-2.0](LICENSE).
