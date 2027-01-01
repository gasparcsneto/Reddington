# JMESPath dependency review

The expression helper uses the independent Rust crate JMESPath 0.5.0. The published archive SHA-256 matches `Cargo.lock`. The archive declares MIT and its VCS metadata points to `9886f60f777bb078a100546dd5a20c7d4b07fe48`. The copyright and full MIT text come from that commit. The catalog and bounded adapter are Reddington code. No upstream workflow, node, test or asset was adopted. [Published archive](https://crates.io/crates/jmespath/0.5.0) · [Pinned license](https://github.com/jmespath/jmespath.rs/blob/9886f60f777bb078a100546dd5a20c7d4b07fe48/LICENSE)

`cargo tree --locked --offline -p jmespath` on Linux x86-64 showed the existing Serde and JSON dependencies at runtime. The host build adds `slug` and `deunicode`. The `slug` WebAssembly-target edge accounts for the other lockfile additions. Those crates are outside the Linux host's active build. Audit their notices again if a WebAssembly host is supported.

See the [exact dependency inventory](jmespath-dependencies.csv) for package versions, scope, checksums and license choices.

The Linux bundle has the applicable notices for the three new active packages. Existing Serde and JSON entries keep their prior terms. [Third-party notices](jmespath-third-party.txt)
