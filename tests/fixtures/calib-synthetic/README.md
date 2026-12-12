# キャリブレーション比較用の合成記録

`calib-compare` のテストで使う、`synthetic_truth` と `after` を含むバージョン 3 の試行記録です。`docs/design/calib-staged.md` 10.8 の指定に従い、`docs/design/calib-accel/synth.py` で生成しました。

| ファイル | 真の倍率 | 加速度の係数（s²） | バイト数 | SHA-256 |
|---|---:|---:|---:|---|
| `scale-107-accel.json` | 1.07 | 0.0025 | 914139 | `18b78bc8bfcbb87e978135c20734bbf10c5d7722df3abe87c071ca238e19f948` |
| `scale-100-static.json` | 1.00 | 0 | 914142 | `b38e007140b1f2171ae974d5c81434d0a7236efb454811cca6e628e460b7741e` |

## 再生成

リポジトリのルートで、NumPy を利用できる Python 3 から実行します。今回の生成環境は Python 3.12.16、NumPy 2.3.5 です。

```bash
fixture_work="$(mktemp -d)"
python3 -I docs/design/calib-accel/synth.py --out "$fixture_work/scale-107" --seed 20261210 --count 1 --scale 1.07 --accel 0.0025 --motion hand
python3 -I docs/design/calib-accel/synth.py --out "$fixture_work/scale-100" --seed 20261210 --count 1 --scale 1.00 --accel 0 --motion hand
cp "$fixture_work/scale-107/attempt-synthetic-20261210-00.json" tests/fixtures/calib-synthetic/scale-107-accel.json
cp "$fixture_work/scale-100/attempt-synthetic-20261210-00.json" tests/fixtures/calib-synthetic/scale-100-static.json
sha256sum tests/fixtures/calib-synthetic/scale-107-accel.json tests/fixtures/calib-synthetic/scale-100-static.json
```

生成時のファイル名はどちらも `attempt-synthetic-20261210-00.json` なので、出力先を分け、内容を変えずに上記の名前でコピーしています。各コマンドを別の一時フォルダーでもう一度実行し、2 件とも元の生成結果とバイト列が一致することを確認しました。

生成に使った `synth.py` の SHA-256 は `854971592d8bb0efcf3e6855700784d277e6c039b7fcaea20f0f25ef52c4597a` です。
