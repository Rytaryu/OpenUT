# OpenUT CI/CD の監査と変更前の計測

調査日: 2026-12-09 JST。対象: #767。基準: main `962e4e5b6b660a60792ef80b7d3e11b52965e657`。

## 現在の構成

| 処理 | 実行契機と権限 | 検査・出力 |
|---|---|---|
| CI (`ci.yml`) | PR opened/synchronize/reopened、main push、毎日のschedule、手動。contents:read | Linux/Windowsでfmt・全機能clippy・全機能test。Windowsのみreleaseの既定exe check、Innoの実パーサー、実eguiキャプチャ。Nodeスクリプト別ジョブ、checksumを両OSで検査。キャプチャPNGだけを保存 |
| Windows build (`build.yml`) | 対象コードのmain pushと手動。contents:read | 既定機能のrelease exe/DLLを生成、ライセンスを収集、実インストーラーを生成してsmoke test。mainだけが開発版zipの元データをartifactに保存。別ブランチの手動実行ではアップロードしない |
| Release candidate (`release.yml`) | v*タグ。contents/id-token/attestations:writeをcandidateジョブだけに付与 | タグ・main履歴・レビュー済みデータの事前確認、既定機能でrelease生成、ライセンス、実インストーラー検査、checksum、来歴証明と検証、draft release作成 |
| CodeQL | GitHubの既定セットアップ。Actions API上は`dynamic/github-code-scanning/codeql` | 通常CIとは別の解析。解析ジョブ成功と検出アラートの有無は別の状態 |
| handoff (`handoff.yml`) | レビュー承認/保留解除、PR/Issue close、CI完了、毎時、手動。contents/PR/issues/actions/id-token:write | default branchのスクリプトだけを実行し、承認済み最新SHAのCIとmain CIを確認してマージする。現行はCodeQL完了を実行契機に含まず、Windows build失敗も直接監視しない |

`verify.sh`はWindowsでrelease既定exeのcheckを追加するが、実exe・DLLのリンク、ライセンス収集、インストーラーsmoke testまでは行わない。PR CI成功と実配布物の成功は同義ではない。

## 成功した実行の計測

GitHub APIのジョブ`started_at`〜`completed_at`をジョブ時間、run`created_at`〜`updated_at`を経過時間として集計した。下の3回ずつに明示的Rustキャッシュはなく、checkout直後から依存クレートのダウンロード・コンパイルが記録されている。CPU等の環境差とソース差があるため、性能差の実験には使わず変更前の参考値とする。

| run | SHA | CI全体の経過時間 | Windows検査ジョブ | Linux検査ジョブ | scriptsジョブ |
|---|---|---:|---:|---:|---:|
| [48118503235](https://github.com/Rytaryu/OpenUT/actions/runs/48118503235) | 962e4e5b | 15分04秒 | 15分00秒 | 3分05秒 | 25秒 |
| [48027798569](https://github.com/Rytaryu/OpenUT/actions/runs/48027798569) | 342ae849 | 16分00秒 | 15分44秒 | 3分12秒 | 30秒 |
| [48012851433](https://github.com/Rytaryu/OpenUT/actions/runs/48012851433) | b3c72315 | 15分22秒 | 15分17秒 | 3分13秒 | 22秒 |
| 中央値 | — | 15分22秒 | 15分17秒 | 3分12秒 | 25秒 |

これらのWindows検査ジョブの開始待ちは4/15/4秒、Linuxは4/16/4秒。待ち時間より処理時間が支配的だった。

| Windows build run | SHA | 全体の経過時間 | ジョブ | exeビルド | DLLビルド | インストーラー生成とsmoke |
|---|---|---:|---:|---:|---:|---:|
| [48056124617](https://github.com/Rytaryu/OpenUT/actions/runs/48056124617) | 9a07fd2a | 6分04秒 | 5分46秒 | 4分57秒 | 1秒 | 18秒 |
| [48027798381](https://github.com/Rytaryu/OpenUT/actions/runs/48027798381) | 342ae849 | 7分53秒 | 7分43秒 | 6分39秒 | 2秒 | 27秒 |
| [48012855112](https://github.com/Rytaryu/OpenUT/actions/runs/48012855112) | b3c72315 | 8分15秒 | 8分10秒 | 7分07秒 | 2秒 | 23秒 |
| 中央値 | — | 7分53秒 | 7分43秒 | 6分39秒 | 2秒 | 23秒 |

成功したリリース候補[48020080144](https://github.com/Rytaryu/OpenUT/actions/runs/48020080144)はジョブ5分33秒、アプリのビルド4分29秒、インストーラー16秒、来歴検証8秒だった。1回だけなので中央値や安定した改善率は出さない。

## Windows検査の内訳

上のCI成功3回のジョブログにある`##verify-step`とCargoの`Finished`の時刻で集計した。テスト実行にはdoctestと各バイナリ起動の間隔を含め、コンパイルとは分離した。単位は秒、小数第1位に丸めた。

| 段階 | 48118503235 | 48027798569 | 48012851433 | 中央値 |
|---|---:|---:|---:|---:|
| fmt | 4.2 | 4.4 | 4.8 | 4.4 |
| clippy | 172.2 | 184.6 | 194.7 | 184.6 |
| test用コンパイル | 270.6 | 286.5 | 265.7 | 270.6 |
| test実行とdoctest | 265.6 | 268.6 | 259.5 | 265.6 |
| release既定exe check | 103.8 | 117.1 | 103.9 | 103.9 |

さらにInno実パーサーの検査は、全機能testの後に既定機能の`cargo test --lib`を実行し、34.08/37.56/35.82秒の再コンパイルが記録されている。正確な対象テストの存在確認と`--ignored --exact`は維持し、機能の集合を揃える改善を先に検討できる。

## 失敗した実行

- [47857484025](https://github.com/Rytaryu/OpenUT/actions/runs/47857484025)（fa48587a）: Windows buildジョブ4分50秒。exeビルド4分15秒の後、インストーラー検査で4秒後に失敗。同じSHAの[CI 47857480581](https://github.com/Rytaryu/OpenUT/actions/runs/47857480581)は成功した。PRで実配布物を検査する必要性を示す事例。
- [47988180682](https://github.com/Rytaryu/OpenUT/actions/runs/47988180682)（ea8f7a77）: リリース候補ジョブ8分10秒。アプリとインストーラーは成功し、checksumで失敗。#782の再発検証では、通常CIだけでなくCodeQLの検出結果も別途扱う。
- [48056120671](https://github.com/Rytaryu/OpenUT/actions/runs/48056120671)（main 9a07fd2a）と[48121222935](https://github.com/Rytaryu/OpenUT/actions/runs/48121222935)（PR #796）: Windowsだけで`run::recording::integration_tests::a_default_live_runtime_reports_the_current_session_without_stopping_or_configuring_it`が失敗。両方とも`src/run/recording/integration_tests.rs:100`の`the current flushed point is included`。キャプチャ画像なしのエラーは、この失敗によって後続テストが走らなかった後のエラー。main 962e4e5bの同じ検査は成功しているため、ソース変更だけで説明できない可能性がある。テストの待ち時間を増やす前に、記録のflushとreport snapshotの境界を調べる。

## 権限と変更の優先順位

公開APIで読めたruleset [Protect main](https://github.com/Rytaryu/OpenUT/rules/28450614)（28450614）は有効で、削除禁止とnon-fast-forward禁止のみ。必須ステータスチェックの規則はこのrulesetにはない。従来のbranch protection APIは接続の権限不足（403 Resource not accessible by integration）で読めず、別の保護がないとは断定できない。設定変更は行っていない。

1. 最新SHAの通常CI、CodeQL解析完了、コードスキャン検出結果を別々に検査する。未実行・実行中・キャンセル・API失敗を成功にしない。元の担当の記録は、公開PR本文だけで上書きできる値にせず、信頼できる履歴と照合する。
2. インストーラーの実生成を、PRのcontents:read環境で検査できるようにする。mainの開発artifactとリリース来歴は現状の信頼境界を維持し、PRの成果物をリリースへ流用しない。
3. 再コンパイルを減らす小さな変更と、Rust依存キャッシュを別のPRで比べる。キャッシュを入れるならOS・固定toolchain・lockfile・feature/profileを区別し、PR由来のキャッシュを特権リリースで復元しない。まず検査専用に限定し、復元時間、ヒット率、保存サイズ、冷間時と温間時の総時間を測る。
4. 文書だけのPRでも現行CIは全検査を行う。分類の誤りで必要な検査を省く危険があるため、本監査だけを根拠に省略しない。日次実行とmain/PR重複も、保護条件と変更後の実測を見てから調整する。

## 残る測定

このファイルは変更前の記録であり、変更後の高速化はまだ実測していない。変更後に代表的なCI/buildを複数回測り、キャッシュなし/冷間/温間、同じ検査内容、成功率を分けて比較する必要がある。#767全体は、この記録だけでは完了しない。元データは各表のrunリンクから確認できる。

## 今回の変更と次の測定

Windows buildをPRでも実行し、mainと同じexe・DLL・ライセンス・インストーラーを検査する。PRから開発版の配布物をアップロードせず、正式リリースは引き続きタグから新しくビルドする。WindowsのInno検査は`--all-features`に揃える。既定機能のrelease checkと実パーサーの検査は残す。

記録テストの保存待ちは、同じ時刻を持つローテーション後のフッターを保存済みTickと誤判定していた。改行まで保存されたTickを待つように修正し、タイムアウトは変更しない。製品の記録処理と報告処理は変更しない。

依存キャッシュ、コンパイル済みキャッシュ、文書のみのPRの検査省略は、今回の変更には含めない。まず変更後のCI/buildを複数回測り、Inno検査の再コンパイル、テストの成功率、PR全体の経過時間と消費ジョブ時間を比較する。配布物のPR検査は検査範囲の追加なので、総ジョブ時間の減少を保証するものではない。

参考にした公式資料（2026-12-09に確認）

- [Code scanning REST API](https://docs.github.com/en/rest/code-scanning/code-scanning): 解析が紐付くコミット・refと、未解決アラートを区別して扱う。
- [Events that trigger workflows](https://docs.github.com/en/actions/reference/workflows-and-actions/events-that-trigger-workflows#workflow_run): 検査完了時の実行と、特権ジョブでPRのコードを実行しない条件を確認する。
- [Dependency caching reference](https://docs.github.com/en/actions/reference/workflows-and-actions/dependency-caching): PRのmerge refとmainのキャッシュの可視範囲、キャッシュのキーと権限を検討する。今回キャッシュを導入したことを示す資料ではない。
