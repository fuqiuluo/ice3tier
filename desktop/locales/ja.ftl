# デスクトップアプリの文言、日本語。基準は zh-CN.ftl です（冒頭の説明を参照）。

language-name = 日本語

## 言語メニュー

language-menu = 言語
language-system = システムに合わせる

## Core とノードの状態を短く：ウィンドウの上部、メニューバーのメニューの 1 行目。

status-connecting = 接続中…
status-not-installed = サービス未インストール
status-stopped = サービス停止中
status-unreachable = サービスに接続できません
status-not-allowed = 権限がありません
status-running = 接続済み
status-down = 切断済み
status-unjoined = ネットワーク未参加
status-revoked = 失効
status-rejected = ネットワークに認識されていません
status-joining = 参加中…
status-starting = 起動中…
status-restarting = 再起動中…
status-stopping = 停止中…
status-config-error = 設定エラー
status-backoff = 起動に失敗、再試行待ち
status-unknown = 不明な状態

## ノードが動いていないときのページ。

page-connecting = ice3tier サービスに接続しています…
page-install-title = ice3tier サービスをインストール
page-install-body = ノードはシステムサービスとしてバックグラウンドで動き、コンピューターの起動時に自動で開始します。インストールには一度だけ管理者の承認が必要です。その後は、このアカウントから権限を昇格せずに管理できます。
page-install = サービスをインストール
page-start-title = ice3tier サービスは停止しています
page-start-body = 起動には管理者の承認が必要です。
page-start = サービスを起動
page-unreachable-title = ice3tier サービスに接続できません
page-no-endpoint = サービスは動いていますが、ローカルインターフェースが開いていません。管理者のターミナルで { $logs } を実行して原因を確認してください。
page-not-found = { $endpoint } で動いているノードはありません。
page-retry = 再試行
page-allow-title = このアカウントはまだ ice3tier を使えません
page-allow-me = 管理者権限で自分を追加
page-join-title = ネットワークに参加
page-join-body = ネットワーク管理者が WebUI で発行した登録トークンを貼り付けてください。
page-token = 登録トークン
page-join = 参加
page-revoked-body = このノードはネットワーク管理者によって失効されました。新しいトークンで参加し直すか、ネットワークから離脱してください。
page-rejected-body = ネットワークがこのノードを認識していません。管理者に削除された可能性があります。新しいトークンで参加し直すか、ネットワークから離脱してください。
page-config-error-title = 設定ファイルにエラーがあります
page-config-path = 設定ファイル：{ $path }
page-reload = 設定を読み込み直す
page-backoff-title = ノードを起動できませんでした
page-retry-in = { $seconds } 秒後に自動で再試行します。
page-retry-now = 今すぐ再試行
page-down-body = ノードは停止しています。ネットワーク内のデバイスからこのコンピューターに接続できません。
page-read-only = このアカウントは閲覧のみで、変更はできません。

## ブラウザでサインインして参加：セルフホストの controller の ID プロバイダーでサインインし、このデバイスを承認します。

page-login-or = またはブラウザでサインインして参加
page-login-address = 参加用アドレス（例：https://join.example.com）
page-login = ブラウザでサインイン
page-login-starting = { $url } に接続しています…
page-login-title = ブラウザでこのデバイスを承認
page-login-body = 開いたページでサインインし、コード、デバイス名、公開鍵のフィンガープリントがここに表示されているものと同じか確かめてから承認してください。
page-login-code = コード
page-login-device = デバイス
page-login-fingerprint = 公開鍵のフィンガープリント
page-login-elsewhere = ブラウザが開きませんか？任意のデバイスで { $uri } を開き、コードを入力してください。
page-login-open = ブラウザを開く
page-login-cancel = キャンセル
page-login-joining = { $network } への参加が承認されました。参加しています…
login-denied = 承認されませんでした：ブラウザでこのデバイスが拒否されたか、承認後に権限が取り消されました。
login-expired = 承認または登録の期限が切れました。もう一度申請してください。
login-wait-timeout = controller からの結果を待つ間にタイムアウトしました。
login-join-unconfirmed = 参加の結果を確認できませんでした。ローカルサービスに再接続したら、端末の状態を確認してください。
login-cancelled = 申請は controller 側でキャンセルされました。
login-registration-finished = controller で登録が完了したためキャンセルできません。デバイスの参加状況を確認してください。
login-cancel-unconfirmed = 待機を停止しました。controller からキャンセルの確認が届いていません。申請の状態を確認してください。
login-core-offline = ローカルサービスとの接続が切れました。再接続するとこの申請を再開します。
page-login-wait-core = { $network } への参加が承認されました。ローカルサービスへの再接続時に承認が有効なら、自動的に参加を再開します。
login-key-changed = 承認待ちの間にデバイスの公開鍵が変わりました。もう一度申請してください。
login-already-joined = このデバイスはネットワーク { $network } に参加しています。先に退出してください。同じ controller 内でネットワークを切り替えるには、管理者に元のノードの削除も依頼してください。
login-busy = ノードが処理中です。しばらくしてからもう一度お試しください。
login-bad-key = ice3tier サービスが返した公開鍵を読み取れません。
login-address-empty = 参加用アドレスを入力してください。
login-address-invalid = 参加用アドレスが URL ではありません。
login-address-not-https = 参加用アドレスには https:// を使ってください（http:// はこのコンピューターのループバックアドレスのみ）。
login-address-credentials = 参加用アドレスにユーザー名やパスワードを含めることはできません。
login-address-query = 参加用アドレスにクエリや # を含めることはできません。
login-unreachable = { $url } に接続できません：{ $error }
login-certificate = { $url } の証明書はこのコンピューターで信頼されていません（{ $error }）。アドレスを確認してください。独自の CA を使う場合は、先にシステムの信頼リストに追加してください。
login-not-enabled = { $url } ではブラウザでのサインインが有効になっていません：アドレスが間違っているか、この controller でブラウザからの参加が無効です。代わりに登録トークンを使うこともできます。
login-refused = controller が申請を拒否しました：{ $message }
login-too-many = controller に申請が集中しています。しばらくしてからもう一度お試しください。
login-bad-answer = controller の応答を読み取れません：{ $error }

## ノードが動いているとき：このデバイスとネットワーク内のデバイス。

device-this-device = このデバイス
device-devices = デバイス · { $count }
device-no-devices = ネットワークにはまだ他のデバイスがありません。
device-direct = 直接
device-relay = 中継
device-unreachable = 到達不可
device-copied = { $address } をコピーしました

## メニュー、ボタン、確認ダイアログ。

menu-connect = 接続
menu-leave = ネットワークから離脱…
menu-leave-question = このネットワークから離脱しますか？
menu-leave-detail = ノードは切断され、ネットワークへの参加情報は削除されます。鍵は残ります。参加し直すには新しい登録トークンが必要です。
menu-leave-confirm = 離脱
menu-uninstall = サービスをアンインストール…
menu-uninstall-question = ice3tier サービスをアンインストールしますか？
menu-uninstall-detail = ノードは停止し、プログラムとサービスの定義はこのコンピューターから削除されます。ID と設定は状態ディレクトリに残り、インストールし直した後も使われます。
menu-uninstall-confirm = アンインストール
menu-cancel = キャンセル
menu-why-install = ice3tier がシステムサービスをインストールしようとしています。
menu-why-start = ice3tier がシステムサービスを起動しようとしています。
menu-why-allow = ice3tier がこのアカウントにこのコンピューターのノードの利用を許可しようとしています。
menu-why-uninstall = ice3tier がシステムサービスをアンインストールしようとしています。
menu-version = デスクトップ { $desktop }
menu-version-with-core = デスクトップ { $desktop } · ノード { $core }

## メニューバーのメニューだけにあるもの。

tray-disconnect = 切断
tray-this-device = このデバイス：{ $name }（{ $address }）
tray-network-devices = ネットワークのデバイス
tray-open = ice3tier を開く…
tray-quit = ice3tier を終了

## うまくいかなかったとき。

error-not-connected = まだ ice3tier サービスに接続していません。
error-closed = ice3tier サービスとの接続が切れました。
error-timeout = ice3tier サービスから応答がありません。
error-restarting = ice3tier サービスは再起動中です。しばらくしてからもう一度お試しください。
error-stopping = ice3tier サービスは停止中です。
error-unreadable = ice3tier サービスの応答を読み取れませんでした。
error-unreachable = ローカルインターフェース { $endpoint } に接続できません：{ $error }
error-impostor = { $endpoint } の相手は ice3tier サービスではありません（所有者：{ $who }）。何も送信していません。
error-core-older = ice3tier サービスがこのアプリより古いバージョンです。サービスをインストールし直すと更新されます。
error-core-newer = ice3tier サービスがこのアプリより新しいバージョンです。アプリを更新してください。
error-refused = ice3tier サービスが接続を拒否しました：{ $message }
error-internal = ice3tier サービスでエラーが発生しました（{ $code }）：{ $message }
error-no-seed = このアプリに付属の i3t が見つかりません：{ $path }
error-no-driver = 仮想ネットワークアダプターのドライバーが見つかりません：{ $path }。これがないと、インストールしたノードは仮想アダプターを作れません。リリースパッケージの wintun.dll をこのアプリと i3t.exe と同じフォルダーに置いてから、もう一度インストールしてください。
error-elevated-failed = 失敗しました。
error-elevated-failed-said = 失敗しました：{ $said }
error-elevated-failed-code = 失敗しました（終了コード { $code }）。
error-elevated-failed-code-said = 失敗しました（終了コード { $code }）：{ $said }
error-no-pkexec = このコンピューターには pkexec がありません。ターミナルで次を実行してください：{ $command }
error-no-account = 現在のアカウントを特定できません：{ $error }
error-settings = 言語の選択を保存できませんでした（{ $path }）：{ $error }

status-exit-warning = 直接接続の遮断を要確認
status-exit-waiting = 会社の出口を待機中
exit-title = 会社の出口
exit-local = ローカル接続
exit-locked = 会社ネットワーク
exit-choose = 出口を選択
exit-offline = オフライン
exit-hint = ゲートウェイを選択します。切断時は選択先にのみ再接続します。
exit-routed = ゲートウェイに接続済みです。
exit-waiting = ゲートウェイと経路を待機中。保護範囲の直接接続は禁止です。
exit-blocked = 会社経由の転送を拒否。保護範囲の直接接続も禁止です。
exit-guard-unknown = 直接接続の遮断を確認できません。機密作業を中断し、ファイアウォールを確認してください。
exit-unsupported = 現在の Core は会社の出口に対応していません。Linux、macOS、Windows のクライアントを更新してください。
exit-needs-network = 仮想アダプターとファイアウォールを有効にし、この端末のゲートウェイ機能を無効にしてください。
exit-off = 会社の出口をオフ
exit-question = ローカル接続に戻しますか？
exit-detail = 現在のネットワークの公開 IP で通信します。直接接続の遮断も解除されます。
exit-confirm = ローカル接続に戻す
exit-phase-off = オフ
exit-phase-arming = 保護を設定中
exit-phase-protected = 保護中
exit-phase-preparing = 切替準備中
exit-phase-finishing = 切替完了処理中
exit-phase-releasing = 解除中
exit-phase-review = 要確認
exit-guard-partial = 保護が不完全です。一部の通信は直接接続する可能性があります。
exit-releasing = 一部の直接接続は復旧済みの可能性があります。解除が完了しない場合は再試行してください。
exit-full = すべての通信
exit-subnets = 社内のみ
exit-lan-on = LAN 許可
exit-lan-off = LAN 遮断
exit-granted = 許可済み
exit-revoked = 権限取消済み
exit-unverified = 権限未確認
exit-cached = コントローラーはオフライン、キャッシュを使用
exit-all-domains = すべてのドメイン
exit-apply-hint = ゲートウェイを押して適用します。社内の宛先は LAN より優先されます。
exit-change-question = 会社ネットワークの設定を変更しますか？
exit-change-detail = 社内のみのモードではインターネットと社外 DNS が直接接続に戻ります。LAN 許可やゲートウェイ変更で新たに保護対象外となる宛先にも直接接続できます。
exit-change-confirm = 変更を適用
exit-settings = ネットワーク
exit-troubleshoot = ネットワークのトラブルシューティング
exit-recover-hint = Core 停止後、通常の解除に失敗した場合のみ使用します。管理者権限が必要です。
exit-recover = 緊急復旧
exit-recover-question = 保護を解除して直接接続に戻しますか？
exit-recover-detail = 選択した出口、会社 DNS、専用経路、ファイアウォール保護を解除します。Core が稼働中の場合は実行しません。
exit-recover-why = 会社ネットワークの保護を解除して直接接続に戻す
exit-recovered = 会社モードはオフです。DNS、経路、ファイアウォール規則と復旧記録を削除しました。
exit-last = 現在の保護は未確認です。最終確認 { $at } · { $state }
exit-unchecked = 上流未確認
exit-denied = 拒否
exit-wait = 待機中
exit-paused = 一時停止
exit-ipv6-block = 遮断
exit-dns-failed = ローカル DNS 障害のため停止中
exit-ready = 転送可能
exit-partial = 一部利用可能
exit-cleaning = 解除処理中
exit-gateway = この端末が会社ゲートウェイです

update-check = デスクトップアプリの更新を確認
update-checking = デスクトップアプリの更新を確認中…
update-downloading = デスクトップアプリを { $version } に更新中…
update-fetch-failed = 更新をダウンロードできません。しばらくしてから再試行してください。
update-invalid = 更新の検証に失敗したため、以前のバージョンを保持しました。
update-install-failed = 更新をインストールできません。書き込み権限と空き容量を確認してください。
update-ready = デスクトップアプリ { $version } をダウンロードしました。再起動するとインストールされます。
update-restart = 今すぐ再起動
update-startup-failed = 新版の起動に失敗したため、元のバージョンを維持しました。手動で再試行できます。
update-restart-version = 再起動してデスクトップアプリ { $version } を使用
update-retry = デスクトップアプリの更新を再試行
