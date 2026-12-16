# キャリブレーションの倍率の履歴の合成

`docs/design/calib-history.md` の 5.2 の表を出した Python のスクリプト。設計担当が書いた。製品のコードではなく、CI では動かさない。製品のコード（`crates/openut-space/src/calib/`）を写したものでもない。計算は `../calib-accel/` の `calibref.py`（参照の実装）と `synth.py`（合成の試行）を使う。

- 要るもの: Python 3 と numpy（2.5.3 で確かめた）。scipy は使わない。
- 乱数は `numpy.random.RandomState`（numpy の版で変わらない固定の系列）。種は（条件、系列、試行）で決まるので、`--workers` を変えても表は変わらない。
- 実物の試行記録は読まない。個人の情報は入っていない。
- 規則の値（入れる条件、件数、幅、外れたときの扱い）は、`calib-history.md` の 3 章と同じ。このスクリプトを動かす前に決めた（12/15 の書き直しで、履歴に入れる値を八の字の推定に替えたときも、値を決めてから動かした）。

| ファイル | 中身 | 文書の節 |
|---|---|---|
| `history_synth.py` | 7 夜 × 2 回の合成の系列で、八の字の推定の履歴を使う方式と使わない方式の、倍率の誤差、完了後の位置誤差、1 m 下の誤差をくらべる（完了後の区間は評価にだけ使う） | 5.2 |

実行の例（レポジトリの最上位で。4 コアで 8 分ほど）:

```
python3 -I docs/design/calib-history/history_synth.py --sequences 200 --workers 4
```
