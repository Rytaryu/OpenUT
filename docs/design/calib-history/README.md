# キャリブレーションの倍率の履歴の合成

`docs/design/calib-history.md` の 5.2 の表を出した Python のスクリプト。設計担当が書いた。製品のコードではなく、CI では動かさない。製品のコード（`crates/openut-space/src/calib/`）を写したものでもない。計算は `../calib-accel/` の `calibref.py`（参照の実装）と `synth.py`（合成の試行）を使う。

- 要るもの: Python 3 と numpy（2.5.3 で確かめた）。scipy は使わない。
- 乱数は `numpy.random.RandomState`（numpy の版で変わらない固定の系列）。種は（条件、系列、試行）で決まるので、`--workers` を変えても表は変わらない。
- 実物の試行記録は読まない。個人の情報は入っていない。
- 規則の値（入れる条件、件数、幅、外れたときの扱い）は、`calib-history.md` の 3 章と同じ。このスクリプトを動かす前に決めた（12/15 の書き直しで、履歴に入れる値を八の字の推定に替えたときも、値を決めてから動かした）。#1130 の値（`adaptive.py`）と、#1326 の σ_m（`adaptive.py` の `MAP_SD`）も、`history_synth.py` に足して動かす前に決めた。
- `owner_sequence.py` の入力は、#1130 の本文に PM が書いた 10 件の倍率と標準誤差（オーナーの PC の記録そのものではない。位置やシリアル番号は入っていない）。

| ファイル | 中身 | 文書の節 |
|---|---|---|
| `history_synth.py` | 7 夜 × 2 回の合成の系列で、八の字の推定の履歴を使う方式と使わない方式の、倍率の誤差、完了後の位置誤差、1 m 下の誤差をくらべる（完了後の区間は評価にだけ使う）。#1130 で、方式 `hist`、夜ごとの揺れ 0.5% と地図の作り直しの条件、使う倍率の動き（系列の中の標準偏差と、続く 2 回の差）を足した。#1326 で、方式 `hist-carry`・`carry-fixed` と、地図を作り直したあとの倍率を乱数で変える 3 つの条件（番号 10〜12）を足した | 5.2、5.5 |
| `adaptive.py` | #1130 の規則（重みつきの Huber の M 推定の中心、夜ごとの揺れと中心の誤差から決める幅、外れの判定、地図が替わったときの消去）の参照の実装。#1326 で、消す前の中心を引き継ぐ形（`clear(carry=True)`）を足した | 3.3、3.4、3.9 |
| `owner_sequence.py` | #1130 の本文の 10 件の ŝ と使う標準誤差を、12/15 の版と #1130 の規則に順に入れたときの、使う倍率の並び（値の選定に使った記録。評価ではない） | 5.1 |
| `owner_maps.py` | PM が調査と Issue に書いた、3 つの地図の ŝ と標準誤差に、いまの形と `hist-carry` を当てたときの、最初の数回の使う倍率（値の選定に使った記録。評価ではない） | 3.9 |

実行の例（レポジトリの最上位で。4 コアで、12/15 の 4 つの条件だけなら 8 分ほど、#1130 の 10 の条件すべてで 22 分ほど）:

```
python3 -I docs/design/calib-history/history_synth.py --sequences 200 --workers 4
python3 -I docs/design/calib-history/history_synth.py --sequences 200 --workers 4 --scenarios 0,1,2,3
python3 -I docs/design/calib-history/history_synth.py --sequences 200 --workers 4 --scenarios 6,8,10,11,12
python3 -I docs/design/calib-history/owner_sequence.py
python3 -I docs/design/calib-history/owner_maps.py
```
