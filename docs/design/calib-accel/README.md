# 加速度の項を入れた倍率の推定の、参照の実装と合成の道具

`docs/design/calib-staged.md` の 10 章（#862）の数を出した Python のスクリプト。設計担当が書いた。製品のコードではなく、CI では動かさない。製品のコード（`crates/openut-space/src/calib/`）を写したものでもない。`walkthrough.md` の 4.3.3 と `calib-staged.md` の式から書いた。

- 要るもの: Python 3 と numpy（2.5.3 で確かめた）。scipy は使わない。
- 乱数は `numpy.random.RandomState`（numpy の版で変わらない固定の系列）。同じ引数なら、同じ表と同じファイルが出る（浮動小数の最後の桁は、計算のライブラリで変わることがある。表は丸めて出す）。
- 個人の情報は入っていない。実物の試行記録は、レポジトリにある 12/1 の 2 件（`tests/fixtures/calib-attempts/`。D-114）だけを読む。

| ファイル | 中身 | 文書の節 |
|---|---|---|
| `calibref.py` | 第 1 段、第 2 段（項なし・項あり）、加速度の出し方、ジャックナイフ、HAC、寄せ方、同時推定（いまの main）の参照の実装 | 10.2、10.3 |
| `synth.py` | 真の値を決めた八の字の試行を作る。`--out` を付けると、製品が再生できる試行記録（版 3、`after` と `synthetic_truth` つき）を書く | 10.8 の 2 |
| `compare_synth.py` | 合成の条件ごとに、方式ごとの倍率の誤差、手の位置と 1 m 下の誤差、完了後の位置誤差を表にする | 10.9 |
| `fixtures.py` | 12/1 の試行記録 2 件を、`calibref.py` で解く | 10.9 |

実行の例（レポジトリの最上位で）:

```
python3 -I docs/design/calib-accel/fixtures.py
python3 -I docs/design/calib-accel/compare_synth.py --trials 100 --workers 4
python3 -I docs/design/calib-accel/compare_synth.py --trials 50 --workers 4 --motions body --scales 1.00,1.07
python3 -I docs/design/calib-accel/synth.py --out <フォルダー> --seed 20261210 --count 5 --scale 1.07 --accel 0.0025 --motion hand
openut calib-replay <フォルダー>/attempt-synthetic-20261210-00.json
```

- `compare_synth.py` の既定（12 条件 × 100 回）は、4 コアで 4 分ほど。
- 試行の種は（条件の番号、回の番号）で決まるので、`--workers` を変えても表は変わらない。
- 条件（`--motions`、`--scales`、`--coefs`）は、ジョブごとに子のプロセスに渡す。子のプロセスの起動の方式（Windows の既定の `spawn`、Linux の既定の `fork`）によらず、同じ表が出る。`--start-method spawn` で、Linux でも `spawn` を試せる（#865 のレビューで直した）。
