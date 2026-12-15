# 12/14 の夜の調査に使ったスクリプト

`docs/research/findings-2026-12-14-night.md` の 4.3 と 4.4 の数値を出した Python のスクリプト。PM が 12/15 の調査のために書いたもので、製品のコードではない（CI の対象外）。計算は `../calib-accel-2026-12-10/` の `calibx.py`、`exp1.py`、`exp2.py`、`exp3.py` を使う（設計の式から書き直したもので、製品の計算を写したものではない）。

- 必要なもの: Python 3、numpy、scipy。
- 入力はキャリブレーションの試行記録（`%LOCALAPPDATA%\OpenUT\calibration-attempts` の `attempt-*.json`）を置いたフォルダー。試行記録はレポジトリに入れていない（D-114）。
- 出力は標準出力の表だけ。個別の位置は出さない。

| ファイル | 内容 | 文書の節 |
|---|---|---|
| `exp10.py` | 完了後の区間の最初の 3・5・10 秒だけで倍率を当てはめ直し、残りの区間で誤差を数える | 4.4 |
| `exp11.py` | 事前分布の中心を、ほかの夜の完了後の区間から求めた倍率の中央値に替えたときの誤差。2 つ目の引数は、使う記録の区間の長さの下限（秒。既定は 8） | 4.3 |

実行の例（このフォルダーで）:

```
python3 exp10.py <フォルダー>
python3 exp11.py <フォルダー>
python3 exp11.py <フォルダー> 2
```

ほかの章の数値は、`openut calib-compare`、`openut calib-replay`、`openut bundle`（main の 46a6fce）と、`../night-2026-12-13/pc_wframe.py`、`pc_wframe_chk.py`、`../calib-accel-2026-12-10/exp9.py` で出した。
