# Hackathon 12 Backend

Honoがプレイヤーのリクエストを受け、RustのクライアントがKubernetesの `NetworkLab` を更新します。[コントローラー](controller/README.md) が変更を監視し、実習用Pod内のネットワークを構成します。1プレイヤーにつき1実習です。

```text
HTTP → Hono → santa-controller request → NetworkLab
                                              ↓
                                Rust Controller → Lab Pod
```

## ローカルで確認する

Node.js 22以上、Rust 1.92以上を使います。実習操作には、[実習環境の起動手順](controller/README.md) に従ってCRDとコントローラーを導入した専用クラスタが必要です。実習用Podは `hostUsers: false` を使用するため、PodのUser Namespaceに対応するコンテナランタイムを使ってください。

```sh
npm ci
cargo build --locked --manifest-path controller/Cargo.toml --bin santa-controller
npm run build
npm test
```

ログインはHTTPSのオリジン(`AUTH_ORIGIN`)と `__Host-` Cookieが前提です。手元でブラウザから試す場合は、HTTPSのトンネルなどを使ってください。`npm test` はGoogleとKubernetes APIを模擬して、ログインから実習の操作までを検証します。

## 認証

Googleアカウントでログインします。学園のアカウント(`@nnn.ed.jp`)だけが通ります。サーバー側で、IDトークンの署名、`email_verified`、`hd`、メールのドメインを検証します。

| メソッド | パス | 動作 |
| --- | --- | --- |
| GET | `/api/auth/google` | Googleのログイン画面へ移動(認可コードフローとPKCE) |
| GET | `/api/auth/google/callback` | Googleからの戻り先。検証に成功するとセッションCookieを発行 |
| GET | `/api/auth/me` | ログイン中のプレイヤーID。未ログインは `401` |
| POST | `/api/auth/logout` | ログアウト。`Origin` が `AUTH_ORIGIN` と一致する必要がある |

- セッションは署名付きの `__Host-lab` Cookie(`HttpOnly`、`Secure`、`SameSite=Lax`、1時間)です。
- プレイヤーIDはGoogleアカウントの `sub` のハッシュ(`g-` と40桁の16進)です。操作先の `player-<id>` はここから決まり、本文やURLからプレイヤー、Namespace、Podを指定することはできません。
- `/api/lab` の書き込み(POST、PUT、DELETE)は、`Origin` が `AUTH_ORIGIN` と一致しないと `403` です。
- `SCHOOL_EMAILS`(カンマ区切り)を設定すると、そのメールアドレスだけを許可します。**未設定なら `@nnn.ed.jp` の全アカウントが入れます。**
- 設定が不足していると、`/api/auth/*` と `/api/lab` は `503` を返します。`GET /` と `GET /healthz` は影響を受けません。

## 実習API

ブラウザでログインしたあと、同じオリジンから呼び出します。

```js
const lab = (path, method = "GET", body) =>
  fetch("/api/lab" + path, {
    method,
    credentials: "same-origin",
    headers: { "Content-Type": "application/json" },
    body: body && JSON.stringify(body),
  });
// 空の実習を作成し、子どもからルーター経由でサンタに絵本をリクエストする
await lab("", "POST", { topology: {} });
await lab("/nodes", "POST", { type: "api", id: "santa", listenPort: 9090 });
await lab("/nodes", "POST", { type: "router", id: "north" });
await lab("/nodes", "POST", { type: "child", id: "yuki", target: "santa", wish: "絵本" });
await lab("/links", "POST", { id: "trunk", a: "north", b: "santa" });
await lab("/links", "POST", { id: "snow", a: "yuki", b: "north" });
const state = await (await lab("")).json();
```

| メソッド | パス | 動作 |
| --- | --- | --- |
| POST | `/api/lab` | 実習を作成。本文なし、または `{}` で3台のデモ構成。`{"topology":{}}` で空の構成 |
| GET | `/api/lab` | 自分の実習の名前、構成、リソースバージョン、コントローラーの状態を取得 |
| GET | `/api/lab/report` | 子どもごとの配送結果と、実際に流れたパケットの記録を取得(下記) |
| POST | `/api/lab/nodes` | ノードを追加。`router` は `ipv4Forwarding` を省略すると有効 |
| DELETE | `/api/lab/nodes/:id` | ノードと関連するリンクを削除 |
| POST | `/api/lab/links` | 2台を接続。IPとインターフェース名を自動割り当て |
| DELETE | `/api/lab/links/:id` | リンクを削除 |
| PUT | `/api/lab/topology` | GETで取得した `resourceVersion` と編集した `topology` を含むJSONで全体を置き換え |
| DELETE | `/api/lab` | 実習の削除を受付。Pod内の配送記録とPCAPも失われる |

### 配送の記録(`GET /api/lab/report`)

実習用Podは、配送が終わるたびに、子ども側とサンタ側の2か所で記録したパケットを1行のJSONにして、Podのログに出します。APIは、プレイヤー自身の実習のPodだけを探して、そのログを読み取ります。

```json
{
  "name": "player-g-…",
  "controllerStatus": { "phase": "Ready", "message": "Lab agent ready" },
  "deliveries": [
    {
      "child": "hana", "target": "api", "wish": "パズル", "state": "delivered",
      "hops": 3, "childAddress": "10.80.0.22", "apiAddress": "192.168.1.10", "port": 8080,
      "packets": [
        { "capture": "to-child", "t": 0.0, "src": "10.80.0.22", "sport": 42424,
          "dst": "192.168.1.10", "dport": 8080, "flags": "S", "ttl": 64, "length": 60,
          "checksumOk": true, "http": null },
        { "capture": "to-api", "t": 0.00002, "src": "10.80.0.22", "sport": 42424,
          "dst": "192.168.1.10", "dport": 8080, "flags": "S", "ttl": 61, "length": 60,
          "checksumOk": true, "http": null }
      ]
    },
    { "child": "yuki", "target": "api", "wish": "絵本", "state": "pending" }
  ]
}
```

- `state` は、配送済みが `delivered`、まだなら `pending` です。`pending` の子どもに `packets` はありません。
- `capture` の `to-child` は子ども側、`to-api` はサンタ側で記録したパケットです。同じパケットの `ttl` の差が、途中のルーターを通った回数です。`hops` は、その回数です。
- `t` は、その配送で最初に記録したパケットからの経過秒、`flags` はTCPフラグ(`S` `F` `R` `P` `A` `U` の順)、`length` はIPv4の全長、`checksumOk` はIPv4とTCPのチェックサムの検証結果、`http` はHTTPの要求行か状態行です。
- 子どもの接続先や希望を変えると、古い記録は返らず、`pending` に戻ります。Podを作り直すと記録は消えます。

書き込みの成功はKubernetesへの保存を示します。反映は非同期で、直後のGETでは `controllerStatus` が未設定または変更前の状態になる場合があります。`Ready` は全員への配送完了を保証しません。[トポロジーの型](controller/schemas/topology.schema.json) と [PCAP取得手順](controller/README.md) も参照してください。

- `400` は不正なJSONまたは形式、`413` は64 KiB超過、`415` はJSON以外の本文、`422` は不正なネットワーク構成です。
- `401` は認証失敗、`404` は実習なし、`409` は作成済み、削除中、または更新競合です。競合したらGETで最新の構成を取得します。
- `503` は設定不足、混雑、またはクラスタとの通信失敗です。タイムアウト時はGETで結果を確認してから再試行してください。

### ゲームの設備を追加する

[PR #20 の設備定義](https://github.com/youtubedream/hackathon-12/blob/7b0d61c7510393f0fe9d6a88a73e785df8301419/santa-network/equipment.js) に合わせて、子どもの家（`child`）、サンタ（`api`）、ルーター（`router`）に次の設備を組み合わせられます。

| `type` | 設備 | 初期ポート数 |
| --- | --- | --- |
| `switch` | スイッチ | 8 |
| `radio` | 無線基地局 | 加入者6、上流1 |
| `firewall` | 透過型ファイアウォール | 2 |
| `dns` | DNSサーバー | 1 |
| `isp` | 通信会社の接続拠点（PoP） | 9 |
| `olt` | 光回線の局側装置 | 10 |
| `splitter` | 光スプリッタ | 加入者8、OLT側1 |
| `ix` | インターネット交換点 | 6 |
| `transit` | トランジット事業者 | 6 |

上の例で `snow` のリンクを追加する代わりに次の操作をすると、子どもがDNSでサンタのIPを調べ、スイッチとルーター経由で手紙を送ります。

```js
await lab("/nodes", "POST", { type: "switch", id: "sw" });
await lab("/nodes", "POST", { type: "dns", id: "names" });
await lab("/links", "POST", { id: "uplink", a: "sw", b: "north" });
await lab("/links", "POST", { id: "lookup", a: "names", b: "sw" });
await lab("/links", "POST", { id: "snow", a: "yuki", b: "sw" });
```

GETとPUTでは追加設備を `topology.equipment` にIDと種類の組で格納します。上の例では `{"sw":"switch","names":"dns"}` です。空の場合は省略できます。既存3種類の格納形式は変わりません。[配線の制約と実習での再現範囲](controller/README.md#ゲームの設備と通信) も参照してください。既存環境で使う前にCRD、コントローラー、実習用Pod、APIのイメージを更新してください。

## Kubernetesへの設定

既存のArgo CD構成ではAPIを `hackathon-12`、実習を `santa-lab-demo` に配置します。API専用ServiceAccountの `lab-api` には、実習Namespaceにある `networklabs` の取得・作成・更新・削除のみを付与しています。配送の記録を返すために、同じNamespaceのPodの取得・一覧と、Podのログの読み取り(`pods/log`)も許可しています。Podの作成・削除や、execの権限は付与していません。

Google Cloudの「OAuthクライアントID」(ウェブアプリケーション)の承認済みのリダイレクトURIに、`<AUTH_ORIGIN>/api/auth/google/callback` を登録します(例: `https://santa.ritzu.dev/api/auth/google/callback`)。

認証情報はSecret `lab-google-auth` に登録します。Gitやチャットには載せず、クラスタに直接作成してください。

```sh
kubectl -n hackathon-12 create secret generic lab-google-auth \
  --from-literal=GOOGLE_CLIENT_ID='<クライアントID>' \
  --from-literal=GOOGLE_CLIENT_SECRET='<クライアントシークレット>' \
  --from-literal=SESSION_SECRET="$(openssl rand -hex 32)" \
  --from-literal=AUTH_ORIGIN='https://santa.ritzu.dev' \
  --from-literal=SCHOOL_EMAILS='a@nnn.ed.jp,b@nnn.ed.jp'   # 省略すると @nnn.ed.jp の全員
kubectl -n hackathon-12 rollout restart deployment/api
```

`SESSION_SECRET` は32文字以上です。変更すると、全員のセッションが無効になります。Secretの登録・更新後はAPIを再起動します。

## 開発時の確認

```sh
npm run build
npm test
cd controller
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
```

`npm test` はテスト用のローカルHTTPサーバーでKubernetes APIを模擬し、Googleの認証も差し替えたうえで、HonoとRustクライアントを通してログイン、プレイヤー間の分離、ノード・配線操作、更新競合、削除を検証します。
