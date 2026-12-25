# 論理モジュール境界検証の共通判定ガイド

## 目的

- 入力経路に共通する前提条件と解析コンテキストの指定を定め、入力経路別のガイドで実行した論理モジュール境界検証の結果を判定する。
- 適合、違反、解析不能、実行エラーを混同せずに判定する。

## 前提条件

- project root、Cargo package、compilation target、target tripleを対象プロジェクトとRust toolchainから確認できること。
- `a3-rust-cruiser` コマンドが利用できること。利用できない場合はセットアップを自動実行せず、不足を報告する。

## 解析コンテキストの指定

- `--target` には、`lib`、`bin:<name>`、`example:<name>`、`test:<name>`、`bench:<name>` のいずれかを指定する。`lib` は `lib:<crate名>` とも書ける。crate名は、`Cargo.toml` の `lib.name`、なければpackage名の `-` を `_` に置き換えた名前とし、一致しなければ終了コード `3` になる。
- 対象プロジェクトがfeature、cfg、解析範囲を明示している場合だけ、対応する`--feature`、`--no-default-features`、`--cfg`、`--include`、`--exclude`を追加する。`default` featureは、`--no-default-features`を指定しない限り有効になる。
- 複数のpackageまたはtargetが対象なら、解析コンテキストごとに独立して実行する。

## 判定基準

- 終了コード `0` / `decision: conformant`: 指定した解析コンテキストでは適合。
  - `analysis_issues` が残る場合は、適合と併せて報告する。`unable to resolve path` は、`policy_impact.outcome` が `none` でも違反を見逃している可能性がある。依存元がルールの対象に含まれるものは、すべてevidenceの位置の名前が指す先を対象ソースで確かめる。許可されない依存先なら違反の見逃し、確かめられなければ未確認として報告し、どちらも検証完了としない。
- 終了コード `1` / `decision: non-conformant`: `violations` を根拠に境界違反または循環依存を報告する。
- 終了コード `2` / `decision: indeterminate`: `analysis_issues` と影響範囲を報告し、適合とは判定しない。
- 終了コード `3`: 引数、入力、解析、または出力処理のエラーとして標準エラーを報告する。
- 終了コードと `decision` が対応しない場合は、結果を採用せず契約不整合として報告する。

## 大規模レポートの読み方

JSONレポートが大きく、全文を出力として扱うと切り詰められる場合に適用する。全文を確認できる場合は従来どおり標準出力を読む。

1. 同じ実行の標準出力（`--format json`）を、作業中に確定した一時パスへ一度だけ保存し、その終了コードを同時に記録する。保存したJSONと終了コードを1組の結果として扱う。
2. 保存したJSONから、最初に `decision`、`violations` の件数、`analysis_issues` の `code` 別件数と `policy_impact.outcome` 別件数を集計する。
3. 詳細は、判断に必要な rule ID、issue code、`affected_scope` と代表例だけを同じJSONから取り出す。「判定基準」で確認を求める `unable to resolve path` は、代表例に絞らない。
4. 実行ファイル、入力、解析コンテキストが変わっていない限り、別の集計のために check を再実行しない。
5. 一部だけを取り出した結果を完全なレポートとして扱わない。判定は「判定基準」に従い、件数だけで `analysis_issues` を無視しない。
6. 不要になった一時ファイルは、手順1で確定した正確なパスだけを削除する。

## 問題・エラー時の切り分け

最初に、実行コマンド、終了コード、`decision`、標準エラー、JSONの `analysis_issues`、package・target・target triple・feature（指定値の `features` と、実際に有効な `effective_features`）・cfg・include・excludeを記録する。問題の分類を推測だけで確定せず、次の順で調査する。`analysis_issues`が残る`non-conformant`では、`indeterminate`の行もissue codeに応じて適用する。

| 観測結果 | 先に調べる場所 | 修正候補 |
| --- | --- | --- |
| コマンド未検出、version不一致、platform非対応、checksum・PATH・install directoryエラー | 製品READMEの導入手順、実行ファイルのversion・実体・PATH | セットアップまたは実行環境。policy入力は変更しない |
| 終了コード `3`、policy入力の欠落・形式不正・引数不正 | 指定した入力パス、YAML boundary policy、resolved-implementation-attribution、package/target指定、`--feature`の名前（packageにない名前は受理されない） | 入力定義または実行指定。正しい入力をツールが拒否する場合だけツールの入力検証を修正候補にする |
| `non-conformant` と `violations` | 違反のrule ID、依存元・依存先、証拠位置、`circular`の`cycle_path`、policyのfrom/to・modules、解決済み帰属 | 依存方向が意図に反するなら対象ソースまたはpolicyを修正し、ruleやowner出力が意図と違うなら各入力のownerを調査する |
| `violations` の依存と同じ依存元・位置から、内部モジュールと外部crateの両方への `dependencies` が出ている | 対象ソースのその名前が実際に指す先。globの取り込み元を特定できないと、両方の依存が出ることがある | 違反側の依存先が実際には使われていなければ、ツールを修正候補にする。`decision`は変えずに、誤検出の疑いとその根拠を併せて報告する。通過させるためだけに対象ソースやpolicyを変更しない |
| `indeterminate` と `analysis.unsupported-analysis-context` | target triple、Cargo feature、rustc cfg、target dependency、`analysis_issues`のaffected scope | 実行コンテキストが不足していれば呼び出し側の指定を修正し、指定済みの有効条件をツールが評価できないならツールの解析境界を修正候補にする |
| `indeterminate` と unsupported macro/name/syntax issue | issue code、reason、affected scope、evidence、`policy_impact`、対象ソースの構文 | 依存を生じないことが契約上証明できる構文ならツールの分類不足を修正候補にし、依存先を変え得る未対応構文は適合へ読み替えず対象ソースまたは解析境界を見直す |
| `indeterminate` と `analysis.normalized-attribution-unresolved` | `normalized_sdd_coverage`の`unresolved_modules`にあるreasonと観測ファイル、resolved-implementation-attributionの帰属 | 帰属の不足・競合はowner側で解消して再生成し、入力ファイルは編集しない。reasonがソースの未観測を示す場合は対象ソースと実行指定を確認し、どちらも正しければツールを修正候補にする |
| `indeterminate` と `analysis.normalized-attribution-missing` | issueが示すモジュールID、それを端点に持つ`dependencies`、`modules`、include・exclude | 解析範囲から外れていれば実行指定を見直す。範囲内なのに`modules`にない場合はツールの観測を修正候補にする |
| `indeterminate` と `analysis.unresolved-reference` | issueのreasonとevidenceが示す`crate`・`self`・`super`起点のパス、参照先の宣言、双方のfeature・cfg | 指定が意図した構成と異なれば実行指定を修正する。意図した構成で参照先がない・無効なら対象ソース、同じ構成でコンパイルできるならツールを修正候補にする |
| `conformant` だが期待と異なる | package/target、include/exclude、policy scope、`unmatched_patterns`、`normalized_sdd_coverage`、JSONの modules/dependencies | 対象範囲や定義が誤っていれば入力定義を修正し、同一の正しい入力を最小fixtureでも誤判定するならツールを修正候補にする |
| 終了コードと `decision` の不一致、JSON schema・orderingの破損 | CLI report、終了コード契約、同一入力の再実行結果 | ツールまたは公開契約の不整合。policy入力の変更で隠さない |

各問題は、次の形式で報告する。

- 事象: コマンド、終了コード、`decision`、主要なissue/violation。
- 原因分類: `tool`、`input-definition`、`target-source`、`environment`、`undetermined` のいずれか。
- 調査先: 実行ファイル、解析コンテキスト、policy、resolved-implementation-attribution、対象ソースの具体的なパス。
- 修正対象: ツール、入力定義、対象ソース、実行指定のいずれか。まだ確定できない場合は無理に修正しない。
- 再検証: 同じ解析コンテキストでの再実行、または原因を分離する最小fixtureと回帰テスト。

`violations` が空であること、issue件数が減ったこと、`--exclude` で問題が消えたことだけを修正完了の根拠にしない。

## 出力

- 実行した解析コンテキストを package、target、target triple、analysis profile とともに示す。
- 使用したpolicy入力をYAMLまたはresolved-implementation-attributionとして示す。resolved-implementation-attribution入力ではowner生成済み一時出力のパスとcoverage結果を示す。
- `non-conformant` では rule ID、依存元、依存先、根拠位置を示す。`circular` では `cycle_path` も示す。
- `analysis_issues` が残る場合は、`decision` にかかわらず、analysis issue code、理由、影響範囲を示す。
- 問題やエラーがある場合は、原因分類、調査先、修正対象、再検証方法を示す。
- 検証全体の結論を示す。対象としたすべての解析コンテキストが `conformant` で、「判定基準」で求める `unable to resolve path` の確認に違反の見逃しと未確認がない場合だけ、検証完了と報告する。

## 注意

- `effective_features` は、選択したpackageのmanifestと指定から求めたもので、依存先のfeatureや、workspaceの他packageとの統合は含まない。`--cfg 'feature="..."'` はソースのcfgだけに効き、optional依存を有効にしない。
- `source-union` profile は、対象プロジェクトが非コンパイル経路を含むソース集合の解析を明示的に求める場合だけ使用する。
- `--policy`と`--resolved-implementation-attribution`は相互排他とする。
- `--exclude` によって消えた依存は検証対象外であり、依存が存在しないことの証拠にはならない。
- `unmatched_patterns` があれば、誤記か、意図した記述かを確認して報告する。policy の pattern の読み方は、references/create-boundary-policy.guide.md の「完了確認」に従う。`--include` の誤記では、解析対象が空のまま `conformant` になり得る。
- `circular` の違反の `source`、`target`、`evidence` は、`cycle_path` の先頭の依存を指す。経路のほかの依存の位置は、`dependencies` から依存元と依存先の組で探し、ruleが `dependency_kinds` を指定していれば種別も合わせる。違反の件数は循環の総数ではなく、直した後に別の循環が報告されることがある。
- 空の `violations` だけを見て適合と判断せず、必ず `decision` と `analysis_issues` を確認する。
