# OpenUT CI/CD の監査と変更前後の計測

調査日: 2026-12-09 JST。追記: 2026-12-10 JST。対象: #767、#808。変更前の基準: main `962e4e5b6b660a60792ef80b7d3e11b52965e657`。変更後の実装・手順の基準: main `6ab88b867b367cd8e28d105dc56d931b1801184c`（#805〜#807をマージ済み）。追記の基準: main `bbc36187ca7cc04c8b78c029ca630ac5c2b53b43`（#840までマージ済み）。時刻の明記がない表は所要時間を示す。

## 変更前の構成

| 処理 | 実行契機と権限 | 検査・出力 |
|---|---|---|
| CI (`ci.yml`) | PR opened/synchronize/reopened、main push、毎日のschedule、手動。contents:read | Linux/Windowsでfmt・全機能clippy・全機能test。Windowsのみreleaseの既定exe check、Innoの実パーサー、実eguiキャプチャ。Nodeスクリプト別ジョブ、checksumを両OSで検査。キャプチャPNGだけを保存 |
| Windows build (`build.yml`) | 対象コードのmain pushと手動。contents:read | 既定機能のrelease exe/DLLを生成、ライセンスを収集、実インストーラーを生成してsmoke test。mainだけが開発版zipの元データをartifactに保存。別ブランチの手動実行ではアップロードしない |
| Release candidate (`release.yml`) | v*タグ。contents/id-token/attestations:writeをcandidateジョブだけに付与 | タグ・main履歴・レビュー済みデータの事前確認、既定機能でrelease生成、ライセンス、実インストーラー検査、checksum、来歴証明と検証、draft release作成 |
| CodeQL | GitHubの既定セットアップ。Actions API上は`dynamic/github-code-scanning/codeql` | 通常CIとは別の解析。解析ジョブ成功と検出アラートの有無は別の状態 |
| handoff (`handoff.yml`) | レビュー承認/保留解除、PR/Issue close、CI完了、毎時、手動。contents/PR/issues/actions/id-token:write | default branchのスクリプトだけを実行し、承認済み最新SHAのCIとmain CIを確認してマージする。現行はCodeQL完了を実行契機に含まず、Windows build失敗も直接監視しない |

`verify.sh`はWindowsでrelease既定exeのcheckを追加するが、実exe・DLLのリンク、ライセンス収集、インストーラーsmoke testまでは行わない。PR CI成功と実配布物の成功は同義ではない。

## 変更前の成功した実行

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

## 変更前のWindows検査の内訳

上のCI成功3回のジョブログにある`##verify-step`とCargoの`Finished`の時刻で集計した。テスト実行にはdoctestと各バイナリ起動の間隔を含め、コンパイルとは分離した。単位は秒、小数第1位に丸めた。

| 段階 | 48118503235 | 48027798569 | 48012851433 | 中央値 |
|---|---:|---:|---:|---:|
| fmt | 4.2 | 4.4 | 4.8 | 4.4 |
| clippy | 172.2 | 184.6 | 194.7 | 184.6 |
| test用コンパイル | 270.6 | 286.5 | 265.7 | 270.6 |
| test実行とdoctest | 265.6 | 268.6 | 259.5 | 265.6 |
| release既定exe check | 103.8 | 117.1 | 103.9 | 103.9 |

さらにInno実パーサーの検査は全機能testの後に既定機能の`cargo test --lib`を実行し、34.08/37.56/35.82秒の再コンパイルが記録されている。正確な対象テストの存在確認と`--ignored --exact`は維持し、機能の集合を揃える改善を先に検討できる。

## 変更前に失敗した実行

- [47857484025](https://github.com/Rytaryu/OpenUT/actions/runs/47857484025)（fa48587a）: Windows buildジョブ4分50秒。exeビルド4分15秒の後、インストーラー検査で4秒後に失敗。同じSHAの[CI 47857480581](https://github.com/Rytaryu/OpenUT/actions/runs/47857480581)は成功した。PRで実配布物を検査する必要性を示す事例。
- [47988180682](https://github.com/Rytaryu/OpenUT/actions/runs/47988180682)（ea8f7a77）: リリース候補ジョブ8分10秒。アプリとインストーラーは成功し、checksumで失敗。#782の再発検証では通常CIだけでなくCodeQLの検出結果も別途扱う。
- [48056120671](https://github.com/Rytaryu/OpenUT/actions/runs/48056120671)（main 9a07fd2a）と[48121222935](https://github.com/Rytaryu/OpenUT/actions/runs/48121222935)（PR #796）: Windowsだけで`run::recording::integration_tests::a_default_live_runtime_reports_the_current_session_without_stopping_or_configuring_it`が失敗。両方とも`src/run/recording/integration_tests.rs:100`の`the current flushed point is included`。キャプチャ画像なしのエラーはこの失敗によって後続テストが走らなかった後のエラー。main 962e4e5bの同じ検査は成功しているため、ソース変更だけで説明できない可能性がある。テストの待ち時間を増やす前に、記録のflushとreport snapshotの境界を調べる。

## 保護設定と当初の改善方針

公開APIで読めたruleset [Protect main](https://github.com/Rytaryu/OpenUT/rules/28450614)（28450614）は有効で、削除禁止とnon-fast-forward禁止のみ。必須ステータスチェックの規則はこのrulesetにはない。従来のbranch protection APIは接続の権限不足（403 Resource not accessible by integration）で読めず、別の保護がないとは断定できない。設定変更は行っていない。

1. 最新SHAの通常CI、CodeQL解析完了、コードスキャン検出結果を別々に検査する。未実行・実行中・キャンセル・API失敗を成功にしない。元の担当の記録は公開PR本文だけで上書きできる値にせず、信頼できる履歴と照合する。
2. インストーラーの実生成を、PRのcontents:read環境で検査できるようにする。mainの開発artifactとリリース来歴は現状の信頼境界を維持し、PRの成果物をリリースへ流用しない。
3. 再コンパイルを減らす小さな変更と、Rust依存キャッシュを別のPRで比べる。キャッシュを入れるならOS・固定toolchain・lockfile・feature/profileを区別し、PR由来のキャッシュを特権リリースで復元しない。まず検査専用に限定し、復元時間、ヒット率、保存サイズ、冷間時と温間時の総時間を測る。
4. 文書だけのPRでも現行CIは全検査を行う。分類の誤りで必要な検査を省く危険があるため、本監査だけを根拠に省略しない。日次実行とmain/PR重複も、保護条件と変更後の実測を見てから調整する。

## #805〜#807の変更

| PR | mainに入った変更 | 維持した検査・境界 |
|---|---|---|
| [#805](https://github.com/Rytaryu/OpenUT/pull/805) | 記録テストで、同時刻のフッターと改行まで保存されたTickを区別する | 製品の記録・報告処理と5秒の待機上限を変更しない |
| [#806](https://github.com/Rytaryu/OpenUT/pull/806) | PRでもmainと同じ既定機能のexe・DLL・ライセンス・インストーラーを生成・検査する。Inno検査を全機能testと同じ機能集合にする | PRはcontents:read、認証情報を残さない。開発版の配布物の保存はmainのみ。正式リリースはタグから新しくビルドする。Innoの対象テストの存在確認と`--ignored --exact`を維持 |
| [#807](https://github.com/Rytaryu/OpenUT/pull/807) | 最新SHAの通常CI・Windows build・CodeQLを確認してからレビューへ通知し、失敗時は保存した元担当へ戻す。mainのCIとWindows buildを別々に監視する | 特権ジョブはdefault branchのスクリプトだけを実行する。解析データと未解決アラートを別々に読む。通常マージの停止、承認済み修復PR1件の例外、mainの回復確認を合成テストで検査する |

現在の必須検査はCIの5ジョブ、Windows buildの1ジョブ、CodeQLの3言語の解析ジョブ・最新SHAのチェック・解析データ・未解決アラートである。CIは引き続きすべてのPR、mainのpush、毎日03:23 JST、手動実行を対象にする。Windows buildにはすべてのPRを追加し、mainのpushのパス条件と手動実行は維持した。handoffは両ワークフローの完了とCodeQLのcheck_run完了でも実行し、毎時の確認も残す。手順は`docs/project/roles/README.md`の6章、`roles/impl.md`、`OPERATING.md`に合わせてある。

## 変更後の成功した実行

対象は#806がmainに入った2026-12-09 05:07:45 JST以降の実行である。次の表は05:17〜05:56 JSTに実行された成功例6組で、同じhead SHAのCIとbuildを対応させた。5組は自然に実行されたPR、1組は既存のmain手動実行であり、この調査のための再実行はしていない。#807のmainへの反映は08:51 JSTなので、その後の運用確認は次の節で区別する。

経過時間とジョブ時間は変更前と同じAPI項目で集計した。開始待ちはrunの`created_at`からジョブの`started_at`までとする。6件の中央値は中央2件の平均で、0.5秒になる値は小数で示す。どの実行にも明示的なRust依存・コンパイルキャッシュはない。ソース、テスト数、ホストの負荷が異なるため、変更前との差を改善率にはしない。

| CI run | head SHA・対象 | 経過時間 | Windowsジョブ | Linuxジョブ | scriptsジョブ | Windows開始待ち |
|---|---|---:|---:|---:|---:|---:|
| [48156483786](https://github.com/Rytaryu/OpenUT/actions/runs/48156483786) | 41898ff6・PR #809 | 14分43秒 | 14分39秒 | 2分50秒 | 19秒 | 3秒 |
| [48155846013](https://github.com/Rytaryu/OpenUT/actions/runs/48155846013) | 8e606c8b・PR #807 | 14分32秒 | 14分28秒 | 3分19秒 | 22秒 | 3秒 |
| [48154471265](https://github.com/Rytaryu/OpenUT/actions/runs/48154471265) | 1ca411fb・main手動 | 15分27秒 | 15分20秒 | 2分50秒 | 23秒 | 6秒 |
| [48153841136](https://github.com/Rytaryu/OpenUT/actions/runs/48153841136) | 5e070976・文書PR #801 | 12分11秒 | 12分08秒 | 3分02秒 | 22秒 | 3秒 |
| [48152449902](https://github.com/Rytaryu/OpenUT/actions/runs/48152449902) | c3205b1b・文書PR #799 | 9分46秒 | 9分43秒 | 4分04秒 | 20秒 | 3秒 |
| [48152065149](https://github.com/Rytaryu/OpenUT/actions/runs/48152065149) | 9c5756f3・PR #807 | 13分51秒 | 13分44秒 | 3分05秒 | 22秒 | 6秒 |
| 中央値 | 6件 | 14分11.5秒 | 14分06秒 | 3分03.5秒 | 22秒 | 3秒 |

Linuxの開始待ちは4/3/5/4/3/4秒、中央値4秒だった。Windowsのジョブ時間は9分43秒〜15分20秒と幅があり、この標本でも開始待ちより処理時間が支配的である。

| Windows build run | head SHA | 経過時間 | ジョブ | exe | DLL | インストーラー生成とsmoke | 開始待ち |
|---|---|---:|---:|---:|---:|---:|---:|
| [48156483943](https://github.com/Rytaryu/OpenUT/actions/runs/48156483943) | 41898ff6 | 5分09秒 | 5分05秒 | 4分19秒 | 1秒 | 17秒 | 3秒 |
| [48155845986](https://github.com/Rytaryu/OpenUT/actions/runs/48155845986) | 8e606c8b | 8分01秒 | 7分56秒 | 6分48秒 | 2秒 | 26秒 | 4秒 |
| [48154476849](https://github.com/Rytaryu/OpenUT/actions/runs/48154476849) | 1ca411fb | 8分19秒 | 8分13秒 | 6分56秒 | 4秒 | 32秒 | 5秒 |
| [48153841195](https://github.com/Rytaryu/OpenUT/actions/runs/48153841195) | 5e070976 | 7分46秒 | 7分43秒 | 6分47秒 | 2秒 | 22秒 | 3秒 |
| [48152449935](https://github.com/Rytaryu/OpenUT/actions/runs/48152449935) | c3205b1b | 6分14秒 | 6分11秒 | 5分20秒 | 1秒 | 19秒 | 3秒 |
| [48152065003](https://github.com/Rytaryu/OpenUT/actions/runs/48152065003) | 9c5756f3 | 7分33秒 | 7分28秒 | 6分30秒 | 2秒 | 20秒 | 4秒 |
| 中央値 | 6件 | 7分39.5秒 | 7分35.5秒 | 6分38.5秒 | 2秒 | 21秒 | 3.5秒 |

6件ともライセンス収集は成功し、所要時間は1/2/2/1/2/1秒だった。5件のPRの配布物アップロードはskipped、main手動実行のアップロードはsuccessである。PRでもインストーラーの生成とsmoke testまで成功したことを、単なるcompile成功と区別できる。

### Windows検査の段階別時間

`##verify-step`とCargoの`Finished`を変更前と同じ方法で集計した。列は上のCI表と同じ順、単位は秒、小数第1位に丸めている。

| 段階 | 48156483786 | 48155846013 | 48154471265 | 48153841136 | 48152449902 | 48152065149 | 中央値 |
|---|---:|---:|---:|---:|---:|---:|---:|
| fmt | 4.4 | 4.4 | 4.3 | 4.7 | 2.9 | 4.2 | 4.4 |
| clippy | 173.6 | 176.7 | 198.4 | 168.3 | 132.1 | 169.8 | 171.7 |
| test用コンパイル | 297.2 | 282.7 | 282.8 | 214.9 | 181.1 | 265.2 | 274.0 |
| test実行とdoctest | 249.5 | 249.3 | 263.5 | 214.5 | 144.4 | 233.7 | 241.5 |
| release既定exe check | 109.3 | 99.1 | 116.6 | 85.1 | 66.9 | 96.3 | 97.7 |
| Innoの存在確認と実行（step全体） | 3 | 3 | 3 | 2 | 3 | 3 | 3 |

Innoの2回のCargo起動で`Finished`までに要した時間は、順に0.51/0.35、0.49/0.40、0.57/0.40、0.40/0.26、0.32/0.21、0.54/0.32秒だった。このstep内に`Compiling`はなく、6件とも対象の1テストが実行され、成功している。変更前にあった34.08〜37.56秒の再コンパイルが、この6件では発生しなかったことを確認できた。CI全体の短縮幅をこの変更だけの効果とは断定しない。

通常のWindows `cargo test`は5件が2,621件成功、#809は2,642件成功で、失敗は0件、既存のignoredは各4件だった。ignoredのうちInnoの1件は後続stepで実行し、残りは接続ドングルが必要な1件とローカル日本語フォントが必要な2件である。これらは既存の実行条件で、今回の高速化で検査を省略していない。

### 成功と取消の件数

成功例の表とは別に、#806のマージ後から#810の開始前まで（2026-12-08 20:07:45〜23:55:59 UTC）に作成された全runを数えた。CIは11件中success 9件・cancelled 2件、Windows buildは11件中success 10件・cancelled 1件で、failureはともに0件だった。取消を含めた成功割合は9/11と10/11、取消を除いた完了分は各9/9と10/10である。いずれも短い観測期間の件数で、長期のテスト安定性を示す値ではない。

取消は[CI 48150211089](https://github.com/Rytaryu/OpenUT/actions/runs/48150211089)・[48189149666](https://github.com/Rytaryu/OpenUT/actions/runs/48189149666)、[build 48150215672](https://github.com/Rytaryu/OpenUT/actions/runs/48150215672)である。concurrencyの設定があることと、個別の取消原因が判明したことは区別する。成功したCI 9件に#805で直した記録テストの同じ失敗はなく、取消2件のテストの進行状況は未確認である。

## 変更後の受け渡しとmainの記録

#807は2026-12-09 08:51:14 JSTにマージされた。[そのマージ実行48190582907](https://github.com/Rytaryu/OpenUT/actions/runs/48190582907)は変更前のhandoffなので、新しい検査条件の運用成功例には数えない。

| 確認した動作 | 実際の記録 | 確認できる範囲 |
|---|---|---|
| 最新SHAの検査中はレビューを保留 | [handoff 48191479802](https://github.com/Rytaryu/OpenUT/actions/runs/48191479802)、[48192111763](https://github.com/Rytaryu/OpenUT/actions/runs/48192111763) | checkoutはmain `6ab88b8`、権限は`SecurityEvents: read`。#810のhead `68c9544`に`required checks pending: next run`。元担当を[保存](https://github.com/Rytaryu/OpenUT/pull/810#issuecomment-7535225319)し、[検査待機](https://github.com/Rytaryu/OpenUT/pull/810#issuecomment-7535225519)とrole:reviewの除去を確認 |
| 失敗を元の実装担当へ返却 | [handoff 48192734094](https://github.com/Rytaryu/OpenUT/actions/runs/48192734094) | 09:06:12 JSTに`required check failure -> role:impl`。[返却中](https://github.com/Rytaryu/OpenUT/pull/810#issuecomment-7535398548)・[返却完了](https://github.com/Rytaryu/OpenUT/pull/810#issuecomment-7535399803)と実ラベルの復帰を確認。後続[48192687310](https://github.com/Rytaryu/OpenUT/actions/runs/48192687310)は`no approval`で重複通知なし |
| mainのCIと配布物の成功 | [CI 48190641221](https://github.com/Rytaryu/OpenUT/actions/runs/48190641221)、[Windows build 48190644483](https://github.com/Rytaryu/OpenUT/actions/runs/48190644483) | main `6ab88b8`で両方success。障害からの回復例とは区別する |

#810の[CI 48191350392](https://github.com/Rytaryu/OpenUT/actions/runs/48191350392)の初回はrun全体がfailure、Windowsのjob `147919679331`がcancelledだった。Linux、scripts、両OSのchecksumはsuccess、[Windows build 48191350240](https://github.com/Rytaryu/OpenUT/actions/runs/48191350240)と[CodeQL 48191347868](https://github.com/Rytaryu/OpenUT/actions/runs/48191347868)もsuccessである。取消jobのログ取得は`BlobNotFound`の404で、原因は断定できない。実装担当による当該jobだけの再実行はattempt 2として09:06:30 JSTに始まり、09:19:51 JST更新のAPI結果でrun全体のsuccessを確認した。head SHAは同じ`68c9544`で、初回の取消と再実行の成功を区別する。

実装担当の[再レビュー依頼](https://github.com/Rytaryu/OpenUT/pull/810#issuecomment-7535667296)後、[検査待機コメント](https://github.com/Rytaryu/OpenUT/pull/810#issuecomment-7535685446)が09:18:50 JSTに記録された。通常CIがsuccessになった後の[handoff 48195037628](https://github.com/Rytaryu/OpenUT/actions/runs/48195037628)も09:21:04 JSTに、後続の[48195232778](https://github.com/Rytaryu/OpenUT/actions/runs/48195232778)も09:22:13 JSTに`required checks pending: next run`を記録している。後続runはmain `6ab88b8`と`SecurityEvents: read`で実行された。成功・待機の項目別状態はログにないため、どの条件が不足しているかはこの記録だけでは特定できない。09:22 JSTまでのコメントに`review-ready`はない。

失敗コメントは失敗した項目名だけを表示するため、返却成功からCodeQLの解析・アラートAPIの読取成功は推定できない。Actionsログに読み取り権限があること、CodeQLの解析ジョブが成功したこと、APIで現在の解析データと未解決アラートを確認できたことは、それぞれ別の証拠である。09:22 JST時点では新しいhandoffによる全検査後のレビュー通知と、CodeQL APIの全成功は未確認だった。その後の復旧は次の追記に記録する。

### 合成データによる障害と回復の確認

main `6ab88b8`で既存の`pr-checks.test.mjs`、`main-health.test.mjs`、`handoff.test.mjs`を実行し、135件が成功、失敗0件だった。偽GitHub APIを使い、実際のmainを故意に失敗させていない。検査ログのSHA-256は`ba9ec7760dbc692764f891f5925397cf39e488f4bf248eeea26c752e14052168`。

確認した条件は必須ジョブ欠落・未完了・取消・旧SHA・読取失敗を成功にしないこと、#782の未解決CodeQLアラート4件、失敗ジョブだけの再実行、同じSHAへの通知再試行と新SHAでの明示的なレビュー再依頼である。mainではCIとWindows buildの独立した失敗、障害Issueの重複防止、通常マージの停止、承認・最新SHAの検査・保留・競合を守った修復PR1件だけの例外、mainで両検査が回復した後のIssue完了を確認する。古いrunの再試行成功で新しい障害を解除しない条件も含む。実運用の障害・修復・回復を観測したという意味ではない。

## 12月10日の運用確認

[#815の完了報告](https://github.com/Rytaryu/OpenUT/issues/815#issuecomment-7556866459)と実際のActions・コメントを照合した。既存の成功した検査や復旧操作は繰り返していない。

| 対象 | 運用で確認した結果 | 限界 |
|---|---|---|
| #809・#811・#812の受け渡し | [読み取り専用の検査ログ](https://github.com/Rytaryu/OpenUT/actions/runs/48287889199/job/148247322133)で、各headの必須6群がsuccess。CodeQL uploadは`analysis-verified`、alertsは`alerts-clear`、両方の`refMode`は`head` | 解析データとアラートAPIの正常読取を確認した当時のheadに対する証拠で、以後のSHAへ流用しない |
| レビュー通知とマージ | [#809](https://github.com/Rytaryu/OpenUT/pull/809#issuecomment-7548973111)・[#811](https://github.com/Rytaryu/OpenUT/pull/811#issuecomment-7548976299)・[#812](https://github.com/Rytaryu/OpenUT/pull/812#issuecomment-7548979456)の最新headへの`review-ready`は各1件。その後に独立レビューとマージを確認 | Draftの#810は引き続き未マージで、`review-ready`なし |
| 作成した回でのCI修正 | #826の[追加Windowsテストの失敗を修正](https://github.com/Rytaryu/OpenUT/pull/826#issuecomment-7550350866)し、[新SHAの必須6群成功](https://github.com/Rytaryu/OpenUT/pull/826#issuecomment-7550837150)後に[レビュー通知](https://github.com/Rytaryu/OpenUT/pull/826#issuecomment-7550871768)、独立レビュー、マージ | 通常の失敗を次の作業回へ戻す旧手順は#815で変更済み。現行は作成者が同じ作業回で修正し、例外的な中断だけ明示的に再開依頼する |
| 現在のmain | `bbc36187`の[CI 48372588199](https://github.com/Rytaryu/OpenUT/actions/runs/48372588199)と[Windows build 48372593691](https://github.com/Rytaryu/OpenUT/actions/runs/48372593691)がattempt 1でsuccess | 現在の成功と、障害からの回復経路の検証は区別する |

### mainの障害と回復

#821はmain `6ab88b8`の[定期CI 48223613308](https://github.com/Rytaryu/OpenUT/actions/runs/48223613308)の失敗で、Windows build自体の障害ではない。[通常マージ停止の記録](https://github.com/Rytaryu/OpenUT/issues/821#issuecomment-7540376351)を維持し、修復PR #822のhead `2c883d8`は必須6群成功後に[独立レビューで承認](https://github.com/Rytaryu/OpenUT/pull/822#issuecomment-7540598429)された。受け渡し自体にも障害があったため、[#823の例外手順](https://github.com/Rytaryu/OpenUT/issues/823)で2026-12-09 15:17:55 JSTに手動で通常マージされた。

マージSHA `f737e23d009f2c80136a4c74ce59480ae91c3cb5`の[CI 48242636422](https://github.com/Rytaryu/OpenUT/actions/runs/48242636422)と[Windows build 48242636414](https://github.com/Rytaryu/OpenUT/actions/runs/48242636414)はsuccessになり、[botが回復を記録](https://github.com/Rytaryu/OpenUT/issues/821#issuecomment-7542572469)して15:30:55 JSTに#821を閉じた。これは実際のCI障害、独立承認した修復、mainの両検査による回復の記録である。Windows buildの障害や、自動処理による限定修復PRのマージが成功した実例には数えない。

追記時にmainのfailure run一覧を`branch=main&status=failure&per_page=100`で取得し、全24件を確認した。`timed_out`・`action_required`・`startup_failure`も個別に取得し、各0件だった。#807反映後のfailureは上のCI 1件で、Windows buildの最後のfailureは変更前の[47857484025](https://github.com/Rytaryu/OpenUT/actions/runs/47857484025)だった。新しい監視がWindows build自体の自然な障害を検出し、通常マージ停止、限定修復、回復解除まで進む運用例は未観測である。合成テストで確認した条件と、この未観測の運用条件を混同しない。

### 保護設定の再確認

| 読み取った範囲 | 結果 | 判断できないこと |
|---|---|---|
| 公開ruleset一覧と[Protect main](https://github.com/Rytaryu/OpenUT/rules/28450614)の詳細 | 有効な1件。default branchを対象に削除禁止とnon-fast-forward禁止。必須チェック・コードスキャン規則はこのrulesetにない。bypass actorは空で、接続のbypassは`never` | 従来のbranch protectionを含め、ほかの保護がないとは断定しない |
| `branches/main`の概要 | `protected: true`。簡略`protection`は`enabled: false`、必須チェックは`off`で一覧は空 | この概要だけでは保護設定全体を確定できない |
| `branches/main/protection` | 403 `Resource not accessible by integration` | 必須チェック、承認、管理者への適用などの従来設定は未確認 |
| `rules/branches/main` | 接続が対応するAPIの範囲外で400 | ブランチに実際に適用される全規則を、この接続では照合できない |
| handoffの必須検査 | 実装はCI、Windows build、CodeQL analysis/result/upload/alertsの6群を照合。#815で解析・アラートAPIの正常読取を確認 | botの検査条件はGitHubのサーバー側保護設定の証拠にはしない。コードスキャン保護の設定・迂回可否は未確認 |

GitHubの設定を変更せず、保護条件が未確認の部分を根拠に検査を削らない。

## ローカルでのキャッシュ比較

2026-12-10 JSTに、Rustソースと検査スクリプトをmain `bbc36187`に固定し、同じ`bash .github/scripts/verify.sh`を冷間と復元後に1回ずつ実行した。冷間は専用の空の`target`から開始した。成功後に`target`を非圧縮tarへ保存し、元の`target`を削除して同じ絶対パスへ復元してから、温間の検査を実行した。2回ともfmt・全機能clippy・全機能test・Nodeの検査を省略していない。

| 固定した条件 | 値 |
|---|---|
| OS・アーキテクチャ | Linux 6.18.64、x86_64、Rust host `x86_64-unknown-linux-gnu` |
| Rust・Cargo・Node | rustc 1.100.0 (`0ef1bc386`)、cargo 1.100.0、Node v24.22.3 |
| lockfile | Cargo.lock SHA-256 `5f60923c95394979d6f73d693a4ee7da3737c3af940e06da9c8d6048c6488c49` |
| 機能・プロファイル | `--all-features --locked`、dev/test、debug情報0、incremental 0、`CARGO_BUILD_JOBS=1` |
| 依存取得 | 両方とも取得済みの同じCargo registryを使用。依存ダウンロードがない状態でコンパイルキャッシュの有無を比較 |
| 保存・復元 | ファイル2,839件、論理サイズ731,708,138バイト、tar 711,434,240バイト。保存2.322秒、復元0.932秒 |

時刻はJST、所要時間は秒で、小数第1位に丸めた。段階の境界は`##verify-step`とCargoの`Finished`を受信した時刻で測った。

| 段階 | 冷間・04:49:35開始 | 復元後・04:55:55開始 |
|---|---:|---:|
| fmt | 2.8 | 2.1 |
| clippy | 61.6 | 0.3 |
| test用コンパイル | 125.1 | 0.2 |
| test実行とdoctest | 134.9 | 134.9 |
| Nodeスクリプト検査 | 26.9 | 32.1 |
| 検査の総時間 | 351.3 | 169.6 |
| 復元時間を含む総時間 | 復元なし | 170.5 |

2回ともRust 2,583件・Node 436件が成功し、失敗・無視・取消は0件だった。冷間は`Compiling`が70行、`Checking`が40行あり、復元後は両方0行だった。全体検査に含まれる`main-health.test.mjs`と`handoff.test.mjs`で、Windows buildだけが失敗した場合の停止、修復PRを1件に限定する条件、旧runの再試行で未回復の障害を解除しないことを確認した。これらは偽APIを使った自動テストで、実際のmainの障害を起こしていない。LinuxではWindows専用のInno検査やrelease既定exe checkは実行しないため、その所要時間は上のActionsの計測を参照する。

冷間ログのSHA-256は`1594e18ad900bff1d5d84e651386b6c85b1be42940778bf77f93d8c46aba99bf`、復元後ログは`6e18a893c1a62f5e0b5b86a5f3654589066f95d41236baaffd9f9be5a94934fe`である。

同じホストでは別の作業ツリーのコンパイルも並行したため、CPU負荷は統制していない。冷間・温間の各1件で、GitHubのWindows runnerとはOS、並列数、debug設定も異なる。ローカル復元は1件成功したが、Actionsのキャッシュ要求は0件で、実際のヒット率、転送時間、圧縮後サイズ、総ジョブ時間は未計測である。復元したローカルファイルを正式リリースやmainの配布物へ渡していない。

## キャッシュと検査範囲の判断

| 対象 | 今回の判断 | 実測と残る条件 |
|---|---|---|
| Innoの再コンパイル | #806の機能集合の統一を維持する | 6件で再コンパイルなし、stepは2〜3秒。対象の存在確認と1テスト実行を保ったまま効果を確認できた |
| Rust依存・コンパイルキャッシュ | 今回は追加しない | ローカルの同じheadでは再コンパイルを避けられたが、約711MBの非圧縮tarを保存した1組の結果である。Actionsの転送・圧縮・復元、Windows、ソース更新時の無効化と実際のヒット率は未計測で、CIの短縮率は出さない。効果を確定できない段階でキャッシュの権限・キー・保存容量の管理を追加しない。PR由来のキャッシュ・成果物を特権リリースへ持ち込まない |
| 文書だけのPR | 全検査を維持する | #799/#801でもWindows CIは9分43秒/12分08秒、buildは6分11秒/7分43秒かかる。一方、文書PRで#806のPR配布物検査も成功した。必要な検査を省く分類条件と、読めていないbranch protectionを確定せずに省略しない |
| PRとmainの実行 | 両方を維持する | PRはマージ前のhead、mainはマージ後の履歴と開発配布物を確認する。PRから配布物を公開せず、mainでアップロード成功を確認した。最新SHAの必須検査とmainの回復判定も参照するため、同じ目的の重複とみなさない |
| 毎日03:23 JSTのCI | 維持する | 対象の成功6件に日次実行は含まれず、削減効果の比較がない。pushがない日のmain検査という既存の目的を残す |
| Windowsのrelease既定exe check | 維持する | 中央値97.7秒で、buildのexe生成と同じ既定機能を一部確認する。全機能testから既定機能へ戻した状態をverify.sh単体でも検査できる条件を保つ。削除するならローカル検査と必須ジョブの再設計が必要で、この計測だけでは実施しない |
| 正式リリース | 変更しない | タグからの新規ビルド、ライセンス、checksum、来歴証明・検証、draft releaseの権限を維持。変更後のリリース候補の新しい標本はなく、改善率を主張しない |

この監査では検査の削除、依存追加、GitHubの保護設定の変更、利用者の操作や実機検証の追加を行わない。

## 未確認の条件と次の作業

#808と#767はWindows build自体の障害・限定修復・回復の運用例と、読み取れない保護設定を未確認として継続する。#815で確認済みの6群の成功、CodeQL APIの正常読取、レビュー通知、同じ作業回でのCI修正は残件から外した。

1. 次に自然にmainのWindows buildが失敗したとき、障害Issueが1件に保たれること、通常マージが停止すること、最新SHAの必須検査と独立承認を満たした修復PRだけが進むこと、main両検査の回復後に停止が解除されることを照合する。観測のためにmainを故意に失敗させない。新たな障害がなければ未観測のままとする。
2. branch protectionとコードスキャン保護は、管理権限で読み取った設定の記録が得られた場合に照合する。現行の接続で403・対象外となるAPIを繰り返し呼び出しても確認済みにはしない。確認するまではGitHubの保護を回避せず、現在の必須検査を維持する。
3. Actionsのキャッシュを後に試す場合は、書き込み権限を付けない検査専用の別PRで行う。Windowsを含む同じSHA・toolchain・lockfile・feature/profileで冷間と復元後を比較し、続いて代表的なRustソースの変更で必要な再コンパイルが起こることを確認する。総ジョブ時間、転送・復元・保存時間、容量、実際の`cache-hit`を分けて測る。ローカルの復元成功をActionsのヒット率や短縮率にしない。正式リリースはタグから新しくビルドする現在の経路を保つ。

参考にした公式資料（2026-12-09に確認）

- [Code scanning REST API](https://docs.github.com/en/rest/code-scanning/code-scanning): 解析が紐付くコミット・refと、未解決アラートを区別して扱う。
- [Events that trigger workflows](https://docs.github.com/en/actions/reference/workflows-and-actions/events-that-trigger-workflows#workflow_run): 検査完了時の実行と、特権ジョブでPRのコードを実行しない条件を確認する。
- [Dependency caching reference](https://docs.github.com/en/actions/reference/workflows-and-actions/dependency-caching): PRのmerge refとmainのキャッシュの可視範囲、キャッシュのキーと権限を検討する。今回キャッシュを導入したことを示す資料ではない。
