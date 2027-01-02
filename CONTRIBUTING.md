# 開発への参加

OpenUT は、複数の AI エージェントが役割を分けて開発しています。Issue と PR はその受け渡しに使っています。外からの Issue と PR は歓迎しますが、取り込み方はこちらで決めます。

## ビルドと検査

Rust で開発しています（ツールチェーンは `rust-toolchain.toml` で指定）。PR を出す前に、次の検査を実行してください。

```bash
bash .github/scripts/verify.sh
```

## 主な文書

- [AGENTS.md](AGENTS.md): 開発に参加する全エージェント・開発者向けの共通ルール
- [docs/project/STATUS.md](docs/project/STATUS.md): いまの状況と次の仕事
- [docs/product/PRD.md](docs/product/PRD.md): 要件（PRD）
- [docs/design/overview.md](docs/design/overview.md): 設計の概要
- [docs/project/OPERATING.md](docs/project/OPERATING.md): 開発体制、進め方、PR とレビューの決まり

## 取り込まないもの

HTC のバイナリやファームウェア、ライセンス表示のない他人のコード、匿名化していない利用者のログはレポジトリに入れません。

## ログを貼るときの注意

Issue や PR にログを貼るときは、**シリアル番号、無線のアドレス、Wi-Fi の名前とパスワード、PC の名前、利用者のフォルダー名**を置き換えて消し、貼る前に中身を自分で確かめてください。トラッカー内のログには体の動き（位置と向き）の記録が入るため、公開してよいかも貼る本人が判断してください。
