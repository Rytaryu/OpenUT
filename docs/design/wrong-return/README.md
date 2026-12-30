# 喪失から戻った位置を、動きの記録で調べるスクリプト

`docs/design/wrong-return.md` の 7 章の Python のスクリプト。設計担当が書いた。製品のコードではなく、CI では動かさない。

- 要るもの: Python 3（標準ライブラリだけ）。
- 入力は、動きの記録（`docs/design/motion-record.md` の 4 章）のセッションのフォルダーか、1 つのファイル。動きの記録はレポジトリに入れない（同じ文書の 7 章）。
- 出力は、時刻、距離、角度だけ。位置は出さない。
- 実物の記録では動かしていない。しきい値は、このスクリプトで記録を読む前に決めた仮の値。

```
python3 -I docs/design/wrong-return/returns.py --self-test
python3 -I docs/design/wrong-return/returns.py [--all] <セッションのフォルダー> ...
```

| 欄 | 中身 |
|---|---|
| `at_s`、`local` | 喪失の始まり（セッションの始まりからの秒、PC の時刻） |
| `dev`、`kind`、`length_s` | トラッカーの番号。`loss`（状態 4）、`gap`（姿勢が 1 秒以上届かない）、`restart`（状態 3 など）。長さ |
| `jump_cm`、`up_cm` | 喪失の前の最後の位置と、戻って 1 秒後の位置の差。そのうちの上下 |
| `turn_loss`、`turn_return` | 喪失のあいだに変わった向きの最大と、戻った最初の報告で急に変わった向き（度） |
| `hmd_cm`、`others_cm` | そのあいだに HMD とほかのトラッカーが動いた距離 |
| `now`、`new` | いまの `resume_guard` の条件と、`wrong-return.md` の 3.2 の条件に当たるか |
| `cycle` | 同じトラッカーの前の短い喪失から、65 分 24 秒の何倍の時刻か（当たらなければ `-`） |
| `before`、`after` | HMD から見たふだんの位置とのずれ（上下 / 水平。cm）。喪失の前の 10 秒と、戻ったあと |
| `undone` | 飛びの分を、鉛直の軸まわりの回転と移動で打ち消したときの `after` |
| `noise` | 喪失の前の 2 分と、それより前のずれ。`label` の線の下限に使う |
| `watched_s`、`label` | `after` を見た長さ。`stayed`（戻ったあとがずれている）、`came_back`（喪失の前がずれている）、`unclear` |
