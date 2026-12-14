# 回転や素早い動きのずれとブレの調べに使ったスクリプト

`docs/research/findings-2026-12-13-motion.md` の数値を出した Python のスクリプト。PM が 12/13 の調べのために書いたもので、製品のコードではない（CI の対象外）。

- 必要なもの: Python 3、numpy、scipy。`dongle_conv.py` は、組み立てた `openut-dongle` も使う。
- 入力は、どれもオーナーの PC の中の記録で、レポジトリには入れていない。
  - `pose-compare` の CSV（`%LOCALAPPDATA%\OpenUT\logs\pose-compare`。部屋の中の位置が入る）。
  - ドングルの記録（`%LOCALAPPDATA%\OpenUT\dongle\sessions` の `*.jsonl.gz`）。
  - キャリブレーションの試行記録（`%LOCALAPPDATA%\OpenUT\calibration-attempts`。D-114）。
- 出力: 標準出力の表だけ。個別の位置は出さない。`dongle_conv.py` だけは、姿勢を並べた `.npz` を書く（位置が入るので、レポジトリに入れない）。

| ファイル | 内容 | 文書の節 |
|---|---|---|
| `pc_pred.py` | `pose-compare` の CSV のデバイスごとに、表示の時刻まで延ばした位置と向きの誤差、行き過ぎ、ゆれを、速さごとに出す | 2.1、3 |
| `pc_pair.py` | 同じトラッカーの 2 つのデバイスの位置を合わせる（本体の座標の決まったずれを入れる場合と入れない場合）。位置と向きの時間の差 | 2.1、3、6 |
| `synth_pair.py` | `pc_pair.py` の確かめに使う合成の CSV を作る（位置と向きを同時に変え、表示の時刻まで誤差なく先読みした 2 つのデバイス） | — |
| `pc_dev.py` | SteamVR が返す角速度の座標。フレームごとの進み方のむら | 3、4.1 |
| `dongle_conv.py` | ドングルの記録 1 件を、姿勢の配列（`.npz`）にする | — |
| `dongle_sim.py` | ドングルの姿勢を、速度と角速度で先へ延ばしたときの誤差。角速度の扱い方ごとの比較 | 2.2、4.1、4.2 |
| `dongle_timing.py` | 姿勢を受け取る間隔と、そのばらつきが位置に出す誤差 | 2.2 |
| `attempts_speed.py` | 試行記録の完了後の誤差を、速さごと、区間の中心からの距離ごとに出す（`../calib-accel-2026-12-10/` の `calibx.py`、`exp1.py`、`exp3.py` を使う） | 5 |

実行の例（このフォルダーで）:

```
python3 pc_pred.py <CSV> 5 10
python3 pc_pair.py <CSV> 5 10
python3 pc_dev.py <CSV>
python3 dongle_conv.py <openut-dongle> <記録.jsonl.gz> s01.npz
python3 dongle_sim.py --yaw -0.185 s*.npz
python3 dongle_timing.py s*.npz
python3 attempts_speed.py <試行記録のフォルダー>
```

`pc_pred.py` と `pc_pair.py` の数字は、CSV の中のデバイスの番号（12/4 の記録では、5〜7 が VIVE Hub のデバイス、8〜10 が OpenUT のデバイス）。
