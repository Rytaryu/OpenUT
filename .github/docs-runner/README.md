# ドキュメント担当の起動のしくみ（オーナーの PC で動かすもの）

ドキュメント担当（Gemini 4 Hydrogen。D-84、D-100）は、オーナーの PC で、Antigravity の CLI（`agy`）をヘッドレスで動かす。このフォルダーには、そのための 3 つのファイルがある。設定の手順は `docs/project/roles/claude-runner.md` の「Google 側」にある。

| ファイル | すること |
|---|---|
| `login.ps1` | 1 度だけ動かす。ドキュメント担当のための GitHub App を通して、オーナーのアカウントの利用者トークンを受け取り（デバイス フロー）、Windows の利用者ごとの暗号化（DPAPI）で `%LOCALAPPDATA%\OpenUT-docs\token.dpapi` に保存する。トークンは画面に出さない |
| `docs-runner.ps1` | Windows のタスク スケジューラが 30 分ごとに動かす。AI は使わずに、オーナーが立てた、`role:docs` の付いた open の Issue・PR があるかを GitHub に聞く。あるときだけ、作業用の複製を main の最新にして、`agy` を 1 回動かす。なければ何もしない |
| `prompt.txt` | `agy` に渡す最初の指示。手順書（`AGENTS.md`、`docs/project/roles/README.md`、`docs/project/roles/docs.md`）を読んで従うように書いてあるだけで、仕事の中身は手順書の側にある |

## 決まり

- **オーナーは、このフォルダーの 3 つのファイルを、PC の別の場所（`C:\OpenUT-docs\runner`）に写して使う。** 作業用の複製の中のファイルを、タスク スケジューラから直接は動かさない（main が変わるたびに、PC で動くスクリプトが黙って入れ替わらないようにするため）。スクリプトを直したときは、PM が `needs-human` で写し直しを頼む。
- 起動するのは、オーナーのアカウントが立てた Issue・PR だけ（公開レポジトリなので、ほかの人が立てたものでは起動しない）。`docs/project/PAUSED` があるあいだは起動しない。
- 同じ Issue・PR では、1 日に 3 回までしか起動しない（ラベルが付いたまま残ったときに、利用枠を使い続けないため）。
- GitHub への書き込みに使うのは、`login.ps1` が保存したトークンだけ。`git` には、このスクリプトとその子のプロセスの中だけで効くヘッダーで渡すので、PC に保存されているオーナー自身のサインインは使われない。
- 記録は `%LOCALAPPDATA%\OpenUT-docs\logs`（起動したか、見つけた番号、`agy` の終わり方）。トークンは記録に出さない。
- 2 つのスクリプトは、Windows PowerShell 5.1 で文字化けしないように、ASCII だけで書いてある。
