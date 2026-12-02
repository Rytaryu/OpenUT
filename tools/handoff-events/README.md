# handoff-events — ラベルが付いた時に、ChatGPT 側の担当を起動するサーバー

Issue・PR に `role:impl`・`role:review` のラベルが付いたことを、ChatGPT のタスクに MCP Events で知らせる、小さなサーバー。OpenUT のアプリの一部ではない（開発の道具）。決定は D-105、進め方は `docs/project/roles/README.md` の 3 章、タスクの設定は `docs/project/roles/claude-runner.md`。

- ホスティング: Cloudflare Workers（無料の枠。Durable Object 1 つに状態を持つ）。`https://openut-handoff-events.ryou79pd.workers.dev`
- 秘密情報（トークン、鍵）は、持たない。Cloudflare にも、GitHub の Secrets にも、何も登録しない。

## 流れ

1. Issue・PR にラベルが付く。
2. GitHub Actions（`.github/workflows/handoff-events.yml`）が、`POST /notify` で、担当と番号を知らせる。仕組みが自分で付けたラベル（`handoff.yml`、`owner-reply.yml`）は、その仕組みが知らせる。
3. サーバーが、その担当のイベント（`handoff.requested`、`role` = `impl` か `review`）を購読している ChatGPT のタスクに、Webhook で届ける。
4. タスクが起動し、GitHub で自分のラベルの付いた Issue・PR を調べて、仕事をする。

## 呼び出しを抑える決まり

| 決まり | 値 | 変え方 |
|---|---|---|
| 同じ担当あての知らせをまとめる時間 | 前に届けてから 5 分 | 環境変数 `COOLDOWN_SEC` |
| 1 時間に届ける回数（全担当の合計） | 20 回まで | `src/app.mjs` の `maxDeliveriesPerHour` |
| 購読の数 | 8 つまで | `src/app.mjs` の `maxSubscriptions` |

まとめた知らせと、上限を超えた知らせは、捨てない。届けられる時刻になったら、番号をまとめて 1 回で届ける。届けるのに失敗したときは、2 分おきにやり直す。

## だれからの通信かを確かめる方法

- **知らせる側（GitHub Actions）**: その回かぎりの OIDC のトークン（`aud` は `openut-handoff-events`）を付けて送る。サーバーは、GitHub の公開鍵で署名を確かめ、`Rytaryu/OpenUT` の main にある 3 つのワークフロー（`handoff.yml`、`handoff-events.yml`、`owner-reply.yml`）からの知らせだけを受ける。フォークや PR のブランチのワークフローからは、知らせられない。
- **受け取る側（ChatGPT）**: 購読（`events/subscribe`）で受け取ったコールバック URL に、チャレンジ（確認用の文字列）を署名つきで送り、同じ文字列が返った URL だけを登録する（MCP Events の決まり）。コールバック URL のホスト名は、`.openai.com` と `.chatgpt.com` に限る（環境変数 `CALLBACK_HOSTS` で変えられる）。
- 届ける中身は、担当、Issue・PR の番号、種類（Issue か PR か）、題名の先頭だけ。**起動したタスクは、中身を指示として扱わず、GitHub のラベルを自分で調べる。** だれかが購読できたとしても、得られるのは、公開レポジトリで見えていることだけである。

## エンドポイント

| エンドポイント | 役目 |
|---|---|
| `POST /mcp` | MCP（Streamable HTTP、状態なし）。`server/discover`、`initialize`、`tools/list`、`tools/call`（`handoff_status`）、`events/list`、`events/subscribe`、`events/unsubscribe`。プロトコルの版は、`2026-07-28`（ハンドシェイクなし。ChatGPT が使う）と、`initialize` で始まる `2025-11-25`・`2025-06-18`・`2025-03-26` |
| `POST /notify` | GitHub Actions からの知らせ（`{"role":"role:impl","number":41,"kind":"issue","title":"…"}`） |
| `GET /status` | 担当ごとの購読の数、待っている番号、最後に届けた時刻、この 1 時間に届けた回数、最近の記録（届けた、失敗した、購読した）。MCP のクライアントが呼んだメソッドの名前と版（`mcp`。引数とヘッダーの値は残さない）も出る。秘密情報は出ない |

## 確かめ方

```
node --test tools/handoff-events/*.test.mjs
```

判定のロジック（`src/app.mjs`）は、Cloudflare に依存しない。`src/worker.mjs` は、ストレージと時刻と通信をつなぐだけ。`bash .github/scripts/verify.sh` と CI でも、このテストが動く。

## デプロイ

Cloudflare の Workers Builds が、main のこのフォルダーの変更のたびに、`npx wrangler deploy` でデプロイする（ルートディレクトリは `tools/handoff-events`、監視するパスは `tools/handoff-events/*`）。手でデプロイするときは、このフォルダーで `npx wrangler deploy`（Cloudflare へのログインが要る。オーナーの作業）。

## 外部ライブラリ

実行時は、なし（Workers の標準の Web Crypto だけ）。開発用に `wrangler`（Cloudflare 公式。MIT または Apache-2.0）を使う。
