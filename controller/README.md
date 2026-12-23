# Santa NetworkLab Controller

1つの `NetworkLab` に対して1つの実習用Podを作ります。子どもの家、ルーター、サンタの家（HTTP API）、追加設備はそれぞれ独立したLinuxネットワーク名前空間（netns）を持ちます。実習中にノードや配線を変更でき、イメージの再ビルドやPodの再起動は不要です。

## 起動する

以下は `controller/` で実行します。Rust 1.92以上、Docker、kubectl、Python 3と、CRDを登録できる専用のLinux検証環境を使います。事前に末尾の権限と制約を確認してください。

```sh
cargo build --locked --bins
docker build -t santa-controller:live-dev .
kubectl config current-context
kubectl apply -k deploy
kubectl wait --for=condition=Established crd/networklabs.network.santa.dev --timeout=60s
export LAB_NAMESPACE=santa-lab-demo
kubectl -n "$LAB_NAMESPACE" rollout status deployment/santa-controller --timeout=120s
kubectl apply -f example.yaml
```

各ノードからイメージを利用できるようにします。レジストリを使う場合は [Deployment](deploy/controller.yaml) の `image` を変更してください。Kustomizeが同じ値を `LAB_IMAGE` に設定します。旧版からの移行時は新しいタグのイメージ、CRD、RBACを一緒に更新します。このとき既存の実習用Podは作り直されるため、必要なキャプチャを先に保存してください。

## 実行中に配線を変える

[example.yaml](example.yaml) の `spec: {}` は [初期構成](src/topology.json) を読み込みます。空の実習から始める場合は作成時に `spec: {topology: {}}` を指定します。

```text
child ─────────── router ─────────── api:8080
                    │
yuki ─── snow ─── north             ← 以下の操作で追加
```

CLIは現在のkubeconfigと `LAB_NAMESPACE` を使います。操作ごとに変更後の構成をJSONで表示します。

```sh
edit_lab() { ./target/debug/santa-controller lab christmas "$@"; }
edit_lab show
edit_lab add child yuki api 絵本
edit_lab add router north
edit_lab connect trunk router north
edit_lab connect snow yuki north

# 配送を待って観測結果を新しいディレクトリに保存する
sh tests/capture.sh "$LAB_NAMESPACE" christmas captures/yuki yuki
python3 tests/verify_capture.py captures/yuki
```

子どもは宛先までの経路ができると `POST /letters` で希望を送り、APIが `200 OK` とプレゼントを返します。未接続の間は待機します。上の例ではルーターを2台通るため、手紙と返答の両方でTTLが2減ります。両端のPCAPでHTTP本文、TCPの接続開始、IPv4とTCPのチェックサム、TTLを検証できます。

```sh
edit_lab disconnect snow
edit_lab connect snow yuki north
edit_lab remove north   # trunk と snow も削除。yuki は残る
edit_lab remove yuki
edit_lab add api shop 9090
edit_lab connect shop-lan router shop
edit_lab add child kai shop train
edit_lab connect kai-lan kai router
```

- `add child ID 宛先APIのID 希望`、`add api ID ポート番号`、`add router ID` で追加します。APIポートは1024〜65535、希望は1〜64文字です。
- `connect リンクID ノードID ノードID` は空いている `ethN` と `10.80.0.0` から順に空きの /30 を選びます。子どもとAPIの接続は各1本までです。ルーターは複数接続でき、端末同士の直結にも対応します。
- `disconnect リンクID` は配線だけを削除します。`remove ノードID` は関連する配線も削除します。各IDは小文字の英字で始まる31文字以内の英小文字、数字、ハイフン、アンダースコアです。1実習につき最大64ノード、128リンクです。
- `edit_lab show > graph.json` で保存し、編集後に `edit_lab apply graph.json` で構成全体を置き換えられます。[JSON Schema](schemas/topology.schema.json) と [Rustの型](src/topology.rs) を参照してください。重複するポート、存在しないリンク端点、重なるサブネットなどは拒否されます。同時編集で競合したら最新の構成を取得してください。

## ゲームの設備と通信

[設備とポート数](../README.md#ゲームの設備を追加する) の `type` を使って `add 種類 ID` で追加します。上の初期構成に町外の家を追加する例です。

```sh
edit_lab add isp east
edit_lab add ix exchange
edit_lab add isp west
edit_lab add olt pon
edit_lab add splitter split
edit_lab add child hana api パズル
edit_lab connect office router east
edit_lab connect east-peer east exchange
edit_lab connect west-peer exchange west
edit_lab connect trunk-west west pon
edit_lab connect fiber pon split
edit_lab connect drop-hana split hana
```

```text
hana ─ split ─ pon ─ west ─ exchange ─ east ─ router ─ api
                      PoP      IX       PoP
```

この例でIPv4のTTLが減るのは両端のPoPとサンタ側のルーターの3か所です。IXの代わりにトランジットを使うと4か所になります。

- **経路選択**　PoPとトランジットはIPv4ルーターとして動き、IXはPoP間をイーサネットで接続します。IXとトランジットの接続先はPoPに限ります。経路はIPホップ数で選び、BGPの広告や契約条件は扱いません。
- **アクセス回線**　基地局の家側、スプリッタの加入者側、OLTの加入者側はポートを分離します。スプリッタの上流はOLT、OLTの上流はPoPです。家にはONUや無線受信機がある想定です。光分岐と無線区間はLinuxブリッジで接続関係を再現します。電波の到達範囲、光の減衰、共有帯域や強化レベルは扱いません。
- **配線**　ブリッジ同士のループ、子どもやPoPとサンタを同じブリッジ網に収める配線は拒否します。サンタ側にルーターを置いてください。既存の2端末直結実習は引き続き使えます。新しい9種にはゲームの初期ポート数を適用し、既存ルーターは従来の接続数を維持します。
- **アドレス**　リンクのアドレス欄は従来どおり両端のアドレスを予約します。ブリッジのポートにはIPv4アドレスを設定しません。ブリッジにつながる端末とルーターには予約したアドレスを /32 で設定し、同一LANの機器やゲートウェイを明示する経路を追加します。配線変更時にも既存端末のIPを維持できます。
- **DNS**　子どもは到達できる最寄りのDNSに `<APIのID>.santa.test` のAレコードを問い合わせます。実習内のUDP 1053番で応答し、TTLは30秒です。非特権プロセスで起動し、外部への問い合わせは行いません。DNSが未設置か経路がない場合は従来どおり設定済みIPで配送します。
- **FW**　透過ブリッジ上のnftablesで、新規接続のTCP SYNを装置全体で毎秒20パケット、バースト10パケットに制限します。これは実習用に決めた値です。Linuxカーネルのブリッジとnftablesのbridgeファミリーが必要です。

## 適用状況と記録

コントローラーは `NetworkLab.spec.topology` を検証し、Podのアノテーションに反映します。Downward APIが `/etc/santa/topology.json` に投影し、Pod内の `santa-lab` が変更のあったnetns、veth、APIプロセスや経路を更新します。ルーターはIPv4転送が有効な経路のうちホップ数が最小のものを使います。

CLIの成功はKubernetesへの保存を表します。Podへの反映には時間差があり、短時間の連続変更はまとめて反映されることがあります。`Ready` はPodに届いた構成が適用済みであることを示し、未接続の子どもも許容します。管理者は次の出力を `edit_lab show` と比較できます。

```sh
uid=$(kubectl -n "$LAB_NAMESPACE" get networklab christmas -o jsonpath='{.metadata.uid}')
kubectl -n "$LAB_NAMESPACE" exec "lab-$uid-lab" -- /usr/local/bin/santa-lab topology
kubectl -n "$LAB_NAMESPACE" logs "lab-$uid-lab"
```

配送成功後は同じ子ども、宛先、希望のままつなぎ直しても再送しません。成功記録の保存前に失敗した場合は再送される可能性があります。子どもの削除や希望・宛先の変更でその子の記録とPCAPを消去します。構成はNetworkLabに残りますが、配送記録とPCAPはPod内の `emptyDir` に保存されるため、Podを作り直すと失われます。実習終了時は必要なPCAPを退避してから `kubectl delete -f example.yaml` を実行します。

## ノードの実装

Pod内で動く `santa-lab` は、各ノードのnetnsと `Box<dyn Node>` を [RunningNode](src/bin/santa-lab/nodes/mod.rs) にまとめて管理します。[lab.rs](src/bin/santa-lab/lab.rs) が構成の差分と配線を扱い、[runtime.rs](src/bin/santa-lab/runtime.rs) がnetns、プロセス、パケットキャプチャの共通処理を提供します。

| 実装 | 担当 |
| --- | --- |
| [child.rs](src/bin/santa-lab/nodes/child.rs) | 手紙の送信、プレゼントの確認、配送記録とPCAPの管理 |
| [api.rs](src/bin/santa-lab/nodes/api.rs) | HTTPの待ち受けと応答、ポート変更時のプロセス交代、死活監視 |
| [router.rs](src/bin/santa-lab/nodes/router.rs) | ルーター、PoP、トランジットのインターフェースごとのIPv4転送 |
| [bridge.rs](src/bin/santa-lab/nodes/bridge.rs) | スイッチ、基地局、FW、OLT、スプリッタ、IXでのフレーム転送 |
| [dns.rs](src/bin/santa-lab/nodes/dns.rs) | DNSの待ち受け、APIのアドレス変更への追従、子どもからの問い合わせ |

[Node trait](src/bin/santa-lab/nodes/mod.rs) の `matches` で同じIDのノードを再利用できるか判定します。役割が変わった場合は古い配線を外してノードを作り直します。配線変更を `connected` と `disconnected` で通知し、全ノードの `configure` が成功してから `on_ready` で通信を開始します。`healthy` で常駐プロセスの状態を確認します。ノードが管理対象から外れると、Rustの `Drop` によりプロセスを終了してからnetnsを解放します。

## 開発とテスト

```sh
cargo fmt --all --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked --bins
sh tests/docker.sh
sh tests/live.sh
```

Dockerテストは外部ネットワークを切り離したコンテナを使います。`docker.sh` は転送の停止・再開と実通信を確認します。`live.sh` は実行中にノードを追加、接続、切断、削除し、元のnetnsのPIDと配送回数を確認します。APIのポート変更、同じIDでの役割変更、転送の切り替えも検証します。追加設備を通る実通信では、IXの切断後にトランジットへ切り替え、両端のPCAPでTTLとHTTP本文を検証します。ローカルでは `./target/debug/santa-controller file ./topology.json add router north` のように同じ操作でJSONを編集できます。コンテナに渡すときはファイルの親ディレクトリを `/etc/santa` に読み取り専用でマウントします。

型を変更した場合は次の定義を再生成します。

```sh
cargo run --locked --bin santa-lab -- schema > schemas/topology.schema.json
cargo run --locked --bin santa-controller -- crd > deploy/crd.json
```

## 権限と制約

- 実習のnetnsをPod本来のネットワークにはつなぎません。送受信を拒否するNetworkPolicyを作ります。対応するCNIが必要で、他の許可ポリシーの影響を受けます。
- 実習用Podは `privileged: false` で、ホストのネットワーク、PID、サービスアカウントトークンを使いません。エージェントはrootで動き、`SYS_ADMIN`、`NET_ADMIN`、`NET_RAW`、`SETUID`、`SETGID` を使います。子ども、API、DNSのプロセスはUID/GID 65532で動きます。
- 実習用Podは `hostUsers: false` でUser Namespaceの中で動きます。Pod内のrootと上記のcapabilityは、ノード上では権限のないUIDに対応します。ノードのカーネルで `user.max_user_namespaces` が0より大きい必要があります。Talos Linuxは既定で0なので、`machine.sysctls` に `user.max_user_namespaces: "11255"` を設定してください。0のままだと、Podは `failed to start noop process for unshare: no space left on device` で起動しません。
- `SYS_ADMIN` は強い権限です。Pod SecurityのBaselineやRestrictedを強制する環境では起動できません。専用環境で信頼できるイメージだけを実行し、利用者にはPodの編集やexec権限を渡さないでください。[Hono API](../README.md) でログインセッションを検証し、同じKubernetes Namespace内で実習を分けます。
