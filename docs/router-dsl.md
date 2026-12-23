# Santa Network Router DSL v0.1.0 設計補足案

元案の第4〜10章に対応する [TypeScriptモジュール](../src/dsl/index.ts) を実装した。モード変更、API、保存、Linuxへの適用は今後の結合に向けた提案。

## 手元で試す

リポジトリ直下で `npm ci` を実行し、`npm test` で単体テストを実行する。次の例は /29 のルーターで IP を変更し、デフォルト経路を設定した場合の JSON を出力する。

```bash
npm run build
node --input-type=module <<'EOF'
import { compile } from "./dist/dsl/index.js"

const context = {
  routerId: "r1",
  hostname: null,
  ipv4Forwarding: false,
  interfaces: [{
    name: "eth0", linkId: "a", address: "10.80.0.2",
    peerAddress: "10.80.0.1", prefixLength: 29
  }],
  otherLinkNetworks: []
}
const source = `hostname tokyo
address eth0 10.80.0.3/29
forward on
default via 10.80.0.1`
console.log(JSON.stringify(compile(source, context), null, 2))
EOF
```

成功時は `data` に設定が入り、失敗時は `errors` に行番号、コード、日本語のメッセージが入る。例えば上の4行目を `default via 10.80.0.4` に変えると、同じサブネットにあっても接続相手の IP と異なるため `UNREACHABLE_GATEWAY` になる。

## 1. プレイヤーから見た操作

5命令と1行1命令の文法を維持する。1回の適用単位は1ルーター。検証では以下の**適用後の設定**を返す。

| 命令 | 省略時 | 指定時 |
| --- | --- | --- |
| `hostname tokyo` | 表示名を維持。未設定なら表示には routerId を使う | 表示名のみ変更 |
| `address eth0 10.80.0.2/30` | 各ポートのIPを維持 | 指定した側のIPのみ変更 |
| `forward off` | 転送状態を維持 | 全ルーターIFの転送を停止。経路は保持 |
| `route 10.80.0.8/30 via 10.80.0.6` | 静的経路は全削除 | 原文中の全経路で置換 |
| `default via 10.80.0.6` | 上記の経路集合に含めて扱う | 宛先を `0.0.0.0/0` に展開 |

**初回適用の注意**　Auto で `hostname tokyo` だけを適用しても Manual に移り、自動経路が消える。Manual で空文字・コメントのみを適用すると静的経路は0件になる。直接接続経路は常に残す。

誤操作防止のため、検証結果に現在と適用後のモード、削除する静的経路、Auto 終了の警告を含める。エディターは適用前にこれを表示する。Auto に戻す操作は別途管理操作とし、空入力には割り当てない。初期ステージを Manual で開始できるなら初回の意図しない切り替えも避けられる。

## 2. DSLモジュールの契約

元案の Command、StaticRoute、RouterConfig、Result、parse → validate → compile を使用する。公開関数は同期・副作用なし。入力配列と context を変更しない。HTTP、認可、永続化、モード切り替えはサービスが担当する。

### 入力の正本

同じ情報を二重に持たないよう、7.3 の型を次の形に絞った。

```ts
export interface InterfaceContext {
  name: string
  linkId: string
  address: string
  peerAddress: string
  prefixLength: number
}

export interface RouterContext {
  routerId: string
  hostname: string | null
  ipv4Forwarding: boolean
  interfaces: readonly InterfaceContext[]
  otherLinkNetworks: readonly string[]
}
```

- サービスは検証済みの単一の Topology から対象ノードの全リンクを両方向とも拾い、対象側を address、反対側を peerAddress にそろえる。otherLinkNetworks は対象ルーターに接続していないリンクだけのネットワークCIDR。隣接リンク同士は別に比較する。
- 現在の静的経路は全置換なのでコンパイル入力から外す。差分表示用の旧経路、routingMode、resourceVersion はサービス側の同じスナップショットに保持する。元案の型を使う場合も二つのCIDR表現に食い違いがあれば内部エラーとする。
- 出力 interfaces は未指定分を含む全ポートのCIDR。既存の非 eth 系ポートも保持し、address での変更は `eth[0-9]+` に限定する。hostname 未指定かつ未設定なら出力表示名は routerId。永続化時は未指定の hostname に表示用の既定値を書き戻さない。サービスで parse 済み命令の有無を参照できるようにする。
- routes は既定経路も含め、宛先IPv4の符号なし数値、続いてプレフィックス長の昇順。記述順による差分をなくす。元案10.3の例では default が先頭になる。

### 解析とエラー

1. UTF-8 で16,384バイトまで。超過したら直ちに LIMIT_EXCEEDED、line は null。LF と CRLF を認め、末尾改行が作る最後の空要素だけを除く。空行・コメント行込みで256行まで。超過時は257行目。
2. 単独の CR は拒否。各行の最初の # 以降を除き、半角空白とタブだけを前後から除去し、同じ2文字の連続で分割する。全角空白を trim で黙認しない。
3. parse は命令名、引数個数、固定語、on/off の順で確認し、1行に最大1件の構文エラーを収集する。失敗時は validate に進まない。成功時は default を展開済みの Command[] を返す。
4. validate は値を確認後、有効な命令の重複を検出し、後出の行に報告する。全ポートの最終状態を作ってから接続関係と経路を調べる。不正なポート設定に起因する二次エラーは抑える。エラーは元の1始まり行番号順。1件でもあれば部分設定を返さない。
5. code は第14章の文字列リテラルの組。API固有の競合・適用失敗は分離する。message には直し方を含める。例「eth0 の相手は 10.80.0.1/30 です。同じ /30 の別のホストIPを指定してください。」

### 値とネットワークの境界

| 条件 | 判定 |
| --- | --- |
| hostname | `^[a-z][a-z0-9_-]{0,30}$`。内部IDの命名規則とは独立 |
| IF | 形式違反は INVALID_INTERFACE、完全一致するポートなしは INTERFACE_NOT_FOUND |
| CIDR | スラッシュ1個、長さは先頭ゼロなしの十進。欠落・範囲外は INVALID_CIDR。IP部は十進4オクテット、先頭ゼロ禁止。違反は INVALID_IPV4 |
| address | RFC1918、/1〜/30。ネットワーク・ブロードキャスト・相手と同じIPは INVALID_ARGUMENT。相手と長さまたはネットワークが違えば SUBNET_MISMATCH |
| リンク間 | 異なる linkId のネットワークを短い方のマスクで比較し、包含も SUBNET_OVERLAP。現行の固定サブネットでは通常は発生しないため比較関数も単体テストする |
| route | /0〜/32。ホスト部が立つ宛先は INVALID_NETWORK_ADDRESS。直接接続ネットワークと完全一致する宛先も同コードで拒否し、直結経路の上書きを防ぐ。より広い・狭い宛先は許可 |
| via | IPv4形式違反または自分のIPは INVALID_GATEWAY。隣接する相手IP以外は UNREACHABLE_GATEWAY。最終宛先への疎通は問わない |
| 重複・上限 | hostname と forward は各1回、address はポートごと、route は宛先CIDRごと。default も1件に数えて65件目で LIMIT_EXCEEDED |

IPv4計算は符号なし32ビットに統一する。JavaScript のシフト数32は0扱いになるため /0 のマスクは明示的に0とする。/32 の宛先にはホスト部がない。

## 3. ステージ設計とテストの具体例

[Topology::connect と validate](../controller/src/topology.rs) は自動作成時に /30 を割り当て、各リンクに共通の prefixLength を持つ。/30 の有効な2アドレスは両端で使用済み。片側だけを変更できる仕様では **/30 で成功する address は現在値の再指定だけ**。IP変更を学ぶステージはあらかじめ /29 で作る。

次の独立した各ケースでは eth0 が 10.80.0.2/29、相手が 10.80.0.1、転送有効、既存の静的経路が1件とする。

| 入力（↵は改行） | 期待結果 |
| --- | --- |
| `default via 10.80.0.1 ↵ address eth0 10.80.0.3/29` | IP変更、経路は default だけ。逆順でも同一 |
| `# memo ↵ forward off` | IP維持、転送停止、静的経路0件 |
| `address eth0 10.80.0.3/30` | ブロードキャスト指定で拒否 |
| `address eth0 10.80.0.2/30` | 1行目 SUBNET_MISMATCH |
| `default via 10.80.0.1 ↵ ↵ route 0.0.0.0/0 via 10.80.0.1` | 3行目 DUPLICATE_ROUTE |
| `route 10.80.0.9/30 via 10.80.0.1` | 1行目 INVALID_NETWORK_ADDRESS。候補は 10.80.0.8/30 |
| `route 192.168.0.1/32 via 10.80.0.4` | 1行目 UNREACHABLE_GATEWAY。同一サブネットだけでは不足 |

元案UTに加え、上限ちょうどと超過（日本語コメントを含む）、末尾改行、/0・/32、128以上の先頭オクテット、入力の不変性を検証する。

## 4. 結合前に合意する事項

- **他ルーターへの影響**　IP変更で隣の Manual 経路の via が無効になる場合は、サービスが変更後の全体を再検証し、該当 address 行を拒否する。隣の設定は自動修正しない。隣接リンク削除でも同じ整合性を保つ。
- **保存**　原文は NetworkLab の spec 内で topology と別のルーター別マップに保存する案。コメントをPodへ投影せず、設定と同じ resourceVersion 条件で一括更新する。原文は最後の入力履歴で、現在値とは別。GET は現在の構造化設定とモードも返す。古い原文を自動適用しない。認可後、PUT は最新スナップショットで再検証し、保存時の競合も409にする。
- **経路**　[Topology::routes_for](../controller/src/topology.rs) でルーターごとに経路を計算し、[Router::configure](../controller/src/bin/santa-lab/nodes/router.rs) で反映する。両方の経路キーを宛先ネットワークとプレフィックス長の組に変更する。追加と削除の両方で /32 固定を外す。Auto は従来の端末 /32、Manual は指定集合のみ。移行時に古い自動 /32 を残すと手動の広い経路より優先される。Auto の探索は従来通り転送可能な Manual ノードも通過し、先の疎通は保証しない。
- **反映**　既存のIF単位の [forward::set](../controller/src/bin/santa-lab/forward.rs) を使う。現行の [Lab Agent の sync](../controller/src/bin/santa-lab/lab.rs) はアドレス差分でもリンクを再作成するため、Pod再起動なしでも瞬断はあり得る。Rust 側でも構造化データを再検証し、管理中の経路だけを差分更新する。
- **完了判定**　202 は保存受付。現行 [LabStatus](../controller/src/resources.rs) は phase と message のみ。Agent が実際に適用した世代と成否を返す経路を別途設計する。失敗時は直前の成功設定への復元を試み、復元の失敗も区別する。Pod稼働だけで成功にしない。

DSL単体の完了条件は5命令の解析、決定的な設定出力、行番号付きエラー、元案UTと上記境界ケースの合格。実通信の受入は別に、同じPod UIDで Auto → Manual → 経路削除 → 再追加、forward off/on、/29 の変更を確認する。転送単独の試験では毎回同じ route を明記し、経路削除の影響と混同しない。
