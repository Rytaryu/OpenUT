# 12/13 の夜の調べに使ったスクリプト

`docs/research/findings-2026-12-13-night.md` の 2 章の数値を出した Python のスクリプト。PM が 12/14 の調べのために書いたもので、製品のコードではない（CI の対象外）。

- 必要なもの: Python 3、numpy。
- 入力は `pose-compare` の CSV（`%LOCALAPPDATA%\OpenUT\logs\pose-compare`。部屋の中の位置が入るので、レポジトリには入れていない）。
- 出力は標準出力の数だけ。位置は出さない。

| ファイル | 内容 |
|---|---|
| `pc_wframe.py` | `pose-latency.md` の 3.4.5 の計算（k、E_A、E_B、ψ、r）と判定 |
| `pc_wframe_chk.py` | 差分の幅としきい値を変えたときの E_A と E_B、記録の前半と後半、軸を限らない回転の当てはめの軸、SteamVR が返した角速度とのくらべ |
| `synth_wframe.py` | `pc_wframe.py` の確かめに使う合成の CSV を作る（世界の側で当てた場合と、デバイスの側で当てた場合） |

実行の例（このフォルダーで）:

```
python3 pc_wframe.py <CSV>
python3 pc_wframe_chk.py <CSV> 1
```

2 つ目の引数は、動かしたトラッカーの `name_number`（`pc_wframe.py` の出力で、回した行がいちばん多い番号）。

ほかの章の数値は、`openut calib-compare`、`openut pose-quality`、`openut bundle`（main の 5707965）と、`../calib-accel-2026-12-10/exp9.py`、`../motion-2026-12-13/attempts_speed.py`（PR #923、PR #943 のブランチ）で出した。
