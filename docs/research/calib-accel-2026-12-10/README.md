# 倍率推定に加速度の項を入れる案の再検証に使ったスクリプト

`docs/research/findings-2026-12-10-calib-accel.md` の数値を出した Python のスクリプト。PM が 12/10 の再検証のために書いたもので、製品のコードではない（CI の対象外）。製品の計算（`crates/openut-space/src/calib/`）を写したものではなく、`docs/design/walkthrough.md` の 4.3.3 と `docs/design/calib-staged.md` の式から書き直した。

- 必要なもの: Python 3、numpy、scipy。
- 入力: キャリブレーションの試行記録（記録の形式のバージョン 3。`%LOCALAPPDATA%\OpenUT\calibration-attempts` の `attempt-*.json`）を置いたフォルダー。試行記録はレポジトリに入れていない（D-114）。
- 出力: 標準出力の表だけ。個別の位置は出さない。
- `exp3.py` の先頭の `D10` と `NEW_MAP` は、12/10 に解析した記録の区切り（試行の開始時刻）。ほかの記録で使うときは書き換える。

| ファイル | 内容 | 文書の節 |
|---|---|---|
| `calibx.py` | 記録の読み込み、補間、加速度の算出、位置と向きの式 | — |
| `fidelity.py` | 書き直した計算が、記録に残る製品の値を再現するかの確認 | 1 |
| `exp1.py` | 倍率 1 の第 1 段、加速度の項あり・なしの倍率、標準誤差、事前分布、完了後の区間の誤差 | 2、3 |
| `exp2.py` | 完了後の区間そのものから求めた倍率 | 3.1 |
| `exp3.py` | 12/10 の 5 試行の比較（同じ試行、別の試行） | 3 |
| `exp4.py` | 加速度の算出方法、時刻オフセット、前半と後半、水平と上下への感度 | 4 |
| `exp5.py` | 最終の変換を加速度の項を入れたまま解く形との比較 | 4.4 |
| `exp6.py` | 前日までの変換と、履歴から作る事前分布 | 6 |
| `exp7.py` | 加速度のほかの補助変数との比較 | 4.5 |
| `synth.py` | 実機の軌跡を使った合成実験 | 5 |
| `exp8.py` | 既定の値を決めたあとに取れた記録での比較（倍率の固定、事前分布の中心を替えた計算）。`findings-2026-12-11-calib-heldout.md` の 1〜3 章 | — |
| `replay_eval.py` | `openut calib-replay` の出力から変換を読み、完了後の区間で評価する。`findings-2026-12-11-calib-heldout.md` の 2 章 | — |

実行の例（このフォルダーで）:

```
python3 fidelity.py <フォルダー>/attempt-*.json
python3 exp3.py <フォルダー>
python3 synth.py <フォルダー> 12
```
