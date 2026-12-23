# Hackathon 12 Backend

Honoがプレイヤーのリクエストを受け、RustのクライアントがKubernetesの `NetworkLab` を更新します。[コントローラー](controller/README.md) が変更を監視し、実習用Pod内のネットワークを構成します。1プレイヤーにつき1実習です。

```text
HTTP → Hono → santa-controller request → NetworkLab
                                              ↓
                                Rust Controller → Lab Pod
```

## ローカルで起動する

Node.js 22以上、Rust 1.92以上を使います。実習操作には、[実習環境の起動手順](controller/README.md) に従ってCRDとコントローラーを導入した専用クラスタが必要です。実習用Podは `hostUsers: false` を使用するため、PodのUser Namespaceに対応するコンテナランタイムを使ってください。

```sh
npm ci
cargo build --locked --manifest-path controller/Cargo.toml --bin santa-controller
kubectl config current-context
export LAB_NAMESPACE=santa-lab-demo
export LAB_TOKEN="$(openssl rand -hex 32)"
export LAB_API_TOKENS="$(node -p 'JSON.stringify({alice:process.env.LAB_TOKEN})')"
npm run dev
```

ローカルのRustクライアントは現在のkubeconfigを使います。実習操作は選択中のクラスタに反映されます。トークンを設定しない場合も `GET /` と `GET /healthz` は利用できます。

## 実習API

各リクエストに `Authorization: Bearer <自分のトークン>` を付けます。管理者がトークンごとに割り当てたプレイヤーIDから、操作先の `player-<id>` が決まります。本文やURLからプレイヤー、Namespace、Podを指定することはできません。

以下の例は上の環境変数を設定したシェルで、サーバーの起動後に実行します。空の実習を作成し、子どもからルーター経由でサンタに絵本をリクエストします。

```sh
lab_api() {
  curl -sS --fail-with-body -H "Authorization: Bearer $LAB_TOKEN" \
    -H "Content-Type: application/json" "$@"
}
lab=http://localhost:3000/api/lab
lab_api -X POST "$lab" -d '{"topology":{}}'
lab_api -X POST "$lab/nodes" -d '{"type":"api","id":"santa","listenPort":9090}'
lab_api -X POST "$lab/nodes" -d '{"type":"router","id":"north"}'
lab_api -X POST "$lab/nodes" -d '{"type":"child","id":"yuki","target":"santa","wish":"絵本"}'
lab_api -X POST "$lab/links" -d '{"id":"trunk","a":"north","b":"santa"}'
lab_api -X POST "$lab/links" -d '{"id":"snow","a":"yuki","b":"north"}'
lab_api "$lab"
```

| メソッド | パス | 動作 |
| --- | --- | --- |
| POST | `/api/lab` | 実習を作成。本文なし、または `{}` で3台のデモ構成。`{"topology":{}}` で空の構成 |
| GET | `/api/lab` | 自分の実習の名前、構成、リソースバージョン、コントローラーの状態を取得 |
| POST | `/api/lab/nodes` | ノードを追加。`router` は `ipv4Forwarding` を省略すると有効 |
| DELETE | `/api/lab/nodes/:id` | ノードと関連するリンクを削除 |
| POST | `/api/lab/links` | 2台を接続。IPとインターフェース名を自動割り当て |
| DELETE | `/api/lab/links/:id` | リンクを削除 |
| PUT | `/api/lab/topology` | GETで取得した `resourceVersion` と編集した `topology` を含むJSONで全体を置き換え |
| DELETE | `/api/lab` | 実習の削除を受付。Pod内の配送記録とPCAPも失われる |

書き込みの成功はKubernetesへの保存を示します。反映は非同期で、直後のGETでは `controllerStatus` が未設定または変更前の状態になる場合があります。`Ready` は全員への配送完了を保証しません。[トポロジーの型](controller/schemas/topology.schema.json) と [PCAP取得手順](controller/README.md) も参照してください。

- `400` は不正なJSONまたは形式、`413` は64 KiB超過、`415` はJSON以外の本文、`422` は不正なネットワーク構成です。
- `401` は認証失敗、`404` は実習なし、`409` は作成済み、削除中、または更新競合です。競合したらGETで最新の構成を取得します。
- `503` は設定不足、混雑、またはクラスタとの通信失敗です。タイムアウト時はGETで結果を確認してから再試行してください。

## Kubernetesへの設定

既存のArgo CD構成ではAPIを `hackathon-12`、実習を `santa-lab-demo` に配置します。API専用ServiceAccountの `lab-api` には、実習Namespaceにある `networklabs` の取得・作成・更新・削除のみを付与しています。APIにPod操作やexec権限は不要です。

プレイヤーIDからランダムなトークンへのJSONオブジェクトをSecretの `players` キーに登録します。IDは英小文字・数字・内部のハイフンで1〜48文字、トークンは英数字・ハイフン・アンダースコアで32〜128文字です。トークンは1人ずつ別に発行し、本人にだけ渡してください。トークン一覧をGitやフロントのビルドに含めないでください。

```sh
# LAB_API_TOKENS に管理対象の全プレイヤーを設定してから実行
printf '%s' "$LAB_API_TOKENS" | kubectl -n hackathon-12 create secret generic lab-api-tokens \
  --from-file=players=/dev/stdin --dry-run=client -o yaml | kubectl apply -f -
kubectl -n hackathon-12 rollout restart deployment/api
```

Secretの登録・更新後はAPIを再起動します。未設定やトークンの重複がある場合は実習APIを無効化します。外部からの利用にはHTTPSを使ってください。

## 開発時の確認

```sh
npm run build
npm test
cd controller
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
```

`npm test` はテスト用のローカルHTTPサーバーでKubernetes APIを模擬し、HonoとRustクライアントを通して認証、プレイヤー間の分離、ノード・配線操作、更新競合、削除を検証します。
