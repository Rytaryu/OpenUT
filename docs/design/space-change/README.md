# SteamVR の空間が変わったときの扱いを、動きの記録で調べるスクリプト

`docs/design/space-change.md` の 3.10 の A と 3.11 の Python のスクリプト。設計担当が書いた。製品のコードではなく、CI では動かさない。

- 要るもの: Python 3（標準ライブラリだけ）。
- 入力は、動きの記録（`docs/design/motion-record.md` の 4 章）のセッションのフォルダーか、1 つのファイル。動きの記録はレポジトリに入れない（同じ文書の 7 章）。
- 出力は、セッションの始まりからの時刻、距離、角度だけ。位置は出さない。
- 実物の記録では動かしていない。値（飛びとみなす速さ、途切れの長さ、通る線など）は、記録を読む前に決めた仮の値。

| ファイル | 中身 | 文書の節 |
|---|---|---|
| `space_step.py` | 空間のイベントのまとまりごとに、HMD の生の姿勢の飛び（時刻、向き、水平の距離）と、トラッカーと HMD の水平の距離（前後 5 秒の中央値）を出す。`--self-test` は、合成の記録で場合 A、場合 B、2 回に分かれた飛び、途切れ、速い首振りを確かめる | 3.10 |
| `headset_check.py` | HMD だけを入力にしたモデルで胴のトラッカーの位置を予測し、保存した変換が合っているかを決める。変換をわざとずらした場合にも通るかを一緒に数える。夜のフォルダーを古い順に 2 つ以上渡す（1 つ前の夜で学ぶ）。`--self-test` は、合成の体で、共通の平行移動と回転、着ける位置の違い、動かない利用者を確かめる。`--synthetic` は、3.11 の表の数を出す | 3.11 |

実行の例（レポジトリの最上位で）:

```
python3 -I docs/design/space-change/space_step.py --self-test
python3 -I docs/design/space-change/space_step.py <セッションのフォルダー>
python3 -I docs/design/space-change/headset_check.py --self-test
python3 -I docs/design/space-change/headset_check.py --synthetic
python3 -I docs/design/space-change/headset_check.py <夜 1 のフォルダー> <夜 2 のフォルダー>@00:42-00:49 ...
```

- `headset_check.py` で除く時間は、フォルダーの後ろに `@HH:MM-HH:MM` を付けて渡す（PC の時刻。終わりの分は除かない。`,` で並べられる）。その時間の見本は、学習にも決定にも使わない。

`headset_check.py` の欄（1 行が 1 回の決定）:

| 欄 | 中身 |
|---|---|
| `local`、`first` | 数え始めた時刻（PC の時刻）。接続、変換の替わり目、空間のイベント、胴のトラッカーのつながり直しのあとの最初の決定なら 1。製品で決めるのは、この回だけ |
| `after_s`、`blocks` | 決まるまでの秒数と、使った点（5 秒の平均）の数 |
| `place_cm`、`up_cm` | 体のいた所での変換の誤り（水平の大きさ、上下）。3.11 の e の大きさと `e_y` |
| `slope_deg` | 誤りが場所で変わる割合を、向きの誤りに直した角度（度） |
| `worn_cm`、`rms_cm` | HMD の向きと一緒に回る差（3.11 の b の大きさ）と、当てはめの残り |
| `result` | `pass`（変換が合っている）、`stay`（案内を残す） |
| `moved by ...` | まとめの行。変換をその分だけずらした場合に通った回数 |
