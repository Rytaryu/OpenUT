# 来歴の証明の検証に使うファイル

`src/update/provenance.rs` が使うファイルの一覧です。設計は `docs/design/release.md` の 16 章にあります。

## `trusted_root.json`（アプリに組み込む）

Sigstore が配布している信頼の根です。内容は変えていません。

- 取得元: `https://tuf-repo-cdn.sigstore.dev/targets/6494e21ea73fa7ee769f85f57d5a3e6a08725eae1e38c755fc3517c9e6bc0b66.trusted_root.json`（targets の 14 版。2026-12-26 に取得）
- SHA-256: `6494e21ea73fa7ee769f85f57d5a3e6a08725eae1e38c755fc3517c9e6bc0b66`

**このファイルを移動したり、名前を変えたりしないでください。** `release.yml` は、以前のバージョンのタグからこのパスで読み、そのバージョンから更新できるかを調べます。

`release.yml` が「outdated」のエラーで止まったら、次の手順で新しい信頼の根に替えます。

1. `gh attestation trusted-root` を実行します。`gh` が Sigstore の署名を検証してから出力します。
2. 出力のうち、`tlogs` に `https://rekor.sigstore.dev` がある行で、このファイルを置き換えます。
3. 上の取得元と SHA-256 を書き直し、`cargo test provenance` を実行します。

レビューでは、手順 1 の出力と JSON の値が同じことを `node .github/scripts/release-check.mjs trusted-root` で確認します。

## `testdata/`（テストだけで使う）

| ファイル | 内容と出どころ |
|---|---|
| `v0.1.0.sigstore.json`、`v0.1.6.sigstore.json` | `release.yml` が作り、GitHub が公開している来歴の証明。GitHub の API（`/repos/Rytaryu/OpenUT/attestations/sha256:<インストーラーの SHA-256>`）の `bundle` を写した |
| `v0.1.6-github-release.sigstore.json` | 同じ API が返す、GitHub がリリースに付けた別の証明。来歴の証明としては通らないことを確認する |
| `rekor-v2-staging.sigstore.json` | Rekor v2 の形の証明。Sigstore の試験用の環境で、GitHub Actions のワークフローが署名した。[sigstore-python](https://github.com/sigstore/sigstore-python/blob/71b63df1aea910fbfe5ba0fb1dc1199a27f56b25/test/assets/a.dsse.staging-rekor-v2.txt.sigstore.json) のテスト用のファイル（Apache-2.0）で、`sigstore-verify` 0.18.0 の配布物から写した |
| `signatures.json` | `ring` の対応表のテスト用の署名。このテストのために OpenSSL で使い捨ての鍵を作って署名した。秘密鍵は残していない |

インストーラーは入れていません。証明に入っているのは、レポジトリの名前と番号、タグ、コミット、Actions の実行の番号だけです。
