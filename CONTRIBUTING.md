# Contributing

Start from a current development branch and keep each change focused. Follow
the [build instructions](README.md) and use an isolated directory for test
profiles. Keep account data, machine paths, credentials, SDK caches and generated
screenshots out of commits. Report security issues [privately](SECURITY.md).

## Local checks

From the standalone checkout, run the following with Python 3.11 or newer.

```sh
python -B scripts/release.py test
```

This runs the offline companion tests and both locked Rust test suites. The
desktop render test runs without a visible window. Add regression coverage
for fixes and test the original failure before changing the implementation.
Remove temporary files and close any processes you start.

On Windows, run `cargo test --locked --features test-fixtures --lib windows_native_store`
in an interactive user session to check the native credential store. This writes
and removes two synthetic markers under a random test service name.

The optional `paired_client` example is a loopback-only QA client. It uses the
`test-fixtures` feature. The scripted Python client in `tests/mcp_client.py`
also needs an isolated test issuer and a coordinator for pairing and revocation.
Those components are outside the public workflow. Never use a real account
with that example. Normal builds omit the fixture feature.

Review scope changes in the CLI, desktop and MCP server together. Avoid adding
new dependencies or collecting identifiers in diagnostics. Keep both Cargo
lockfiles current. Update the local [guide](docs/integration.md) and tests
when command behavior changes.

## Release review

Both crate manifests use the same semantic version. Use an explicit prerelease
suffix for previews. Update both lockfiles and review dependency and license
changes. Update the source allowlist in `scripts/release.py` when adding files.

1. Review the source, security reports, dependencies, asset permissions and
   the contents of the standalone checkout. The manager has its own history.
   Never include SDK caches, browser internals or server sources.
2. In the public repository, run **Manager review** on the default branch.
   Enter the full reviewed commit SHA. The workflow runs tests and builds on
   standard [GitHub-hosted runners](https://docs.github.com/en/actions/reference/runners/github-hosted-runners).
   Pull requests run tests only. No workflow creates a tag or publishes a release.
3. Inspect each target's archive within three days. Verify SHA-256, file names,
   third-party notices, executable architecture and native dependencies.
   The Linux x64 review also includes a source ZIP. Check the relevant signing and
   notarization requirements before distributing a Mac build.
4. Qualify **each target offered for download** with the published SDK and its
   signed browser under a temporary, authorized QA license. Verify pairing,
   scopes, installation, update, profile isolation, capacity limits, session
   closure, interruption, revocation, crash recovery and sustained resource use.
   Revoke the test license and verify cleanup. Record the commit, package
   versions, test environment, evidence and remaining gaps. Repeat the checks
   if the executable changes.
5. Create a draft at the reviewed commit with a `v` version tag. Attach only
   qualified native archives, the reviewed source and SHA-256 files.
   For Windows x64, [build and check setup](docs/INSTALLER.md) from the
   same reviewed ZIP and include its hash in the signed release metadata. List the
   tested operating systems, known limitations and untested combinations.
   A maintainer approves publication separately. A CI build is not evidence
   of a successful licensed session.

To reproduce a target locally, use a clean standalone checkout with no existing
review output for that target. Replace the two placeholders in the command.

```sh
python -B scripts/release.py review --commit <reviewed-full-sha> --target <target>
```

The script requires a matching native toolchain and writes into `release/<target>`.
Add `--source` to include a source ZIP on a builder other than Linux x64.
Packaging excludes local profiles, SDK installations and browser payloads.
Keep existing candidate output until its review is complete.

| Target | Standard hosted runner | Rust host | Review scope |
| --- | --- | --- | --- |
| `windows-x64` | `windows-latest` | `x86_64-pc-windows-msvc` | Native |
| `linux-x64` | `ubuntu-24.04` | `x86_64-unknown-linux-gnu` | Native and source |
| `macos-arm64` | `macos-15` | `aarch64-apple-darwin` | Native |
| `macos-x64` | `macos-15-intel` | `x86_64-apple-darwin` | Native |
| `windows-arm64` | `windows-11-arm` | `aarch64-pc-windows-msvc` | Experimental |
| `linux-arm64` | `ubuntu-24.04-arm` | `aarch64-unknown-linux-gnu` | Experimental |

Windows and Linux ARM64 are **experimental review targets**. Keep their
archives out of downloads until each passes step 4 on native hardware.
The workflow requests [native Python 3.12](https://github.com/actions/setup-python#supported-architectures)
for both. Run `python -B scripts/release.py test --target <target>` to check
the Rust host and the Python interpreter used by the stdio tests. On Windows
ARM64, put native `python.exe` and Clang on `PATH` and install the ARM64 MSVC
build tools. On Linux ARM64, use native `python3` and the development packages
listed in the workflow. Inspect the included license index against both
locked dependency graphs for that exact target.
