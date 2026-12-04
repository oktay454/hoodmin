# Arayüzü Hoodmin veya Nginx ile sunma

Hoodmin tek Debian paketiyle iki sunum biçimini destekler. İkisi de aynı istemci taraflı uygulamayı (SPA) kullanır; bütün ekranlar tarayıcıda oluşturulur. Yönetim API'si `/api/manage`, VPN sunucusu protokolü `/api/agent` ve `/api/tower` altındadır. Tarayıcı ve API aynı genel HTTPS alan adını kullanır; ayrı CORS veya ikinci oturum yapılandırması gerekmez.

Arayüz adresleri `/`, `/servers`, `/access-keys`, `/sessions`, `/account` biçimindedir. Sunucu ayrıntısı `/servers/KIMLIK/configuration` olur.

Nginx paket için isteğe bağlıdır (`Suggests`); Hoodmin kurulumu otomatik getirmez. Nginx kullanan makinede ayrıca `apt install nginx` çalıştırın. Ayrı kapsayıcıdaki Nginx, özel ağ üzerinden doğrudan Hoodmin'e bağlanabilir; Hoodmin makinesinde ikinci Nginx gerekmez. Panelin sertifika aracı HTTPS sonlandıran makinede bulunur. VPN [AutoSign](autosign.md) istemcisi Hoodmin’de yerleşiktir; bunun için Certbot kurulmaz.

## Ayrı Nginx için dinleme adresi

`/etc/hoodmin/hoodmin.json` dosyasındaki ilgili alanları ayarlayın. Örnekte Hoodmin IP'si `192.0.2.20`, Nginx'in arka uca bağlanırken kullandığı kaynak IP `192.0.2.10` olarak gösterilmiştir; bunları gerçek kapsayıcı IP'leriyle değiştirin:

```json
"listen": "192.0.2.20:3080",
"trusted_proxies": ["192.0.2.10"],
"public_origin": "https://hoodmin.example.com"
```

Varsayılan dinleyici `127.0.0.1:3080` kalır. Loopback dışındaki bir adres veya `0.0.0.0:3080` için `trusted_proxies` tanımlamak zorunlu değildir. Alan atlanabilir veya `[]` olabilir; doğrudan bağlantılar kabul edilir. Liste bağlantı erişimini kısıtlamaz; yalnız istemci IP başlığına hangi vekiller için güvenileceğini belirler. Tekil IPv4/IPv6 adresleri ve CIDR ağları birlikte kullanılabilir; 64 kayıt sınırı yoktur. Örneğin:

```json
"trusted_proxies": ["192.0.2.10", "10.0.3.0/24", "2001:db8::/64"]
```

İstemci IP'si yalnız yerel loopback veya listede eşleşen soket kaynaklarından gelen geçerli `X-Real-IP` başlığından alınır. Diğer bağlantılarda başlık dikkate alınmaz ve gerçek soket IP'si kullanılır. Başlık yoksa veya geçersizse de soket IP'si kullanılır. Diğer vekil başlıkları uygulamaya aktarılmaz. Tüm IPv4/IPv6 kaynaklarını vekil olarak tanımak isterseniz `0.0.0.0/0` ve `::/0` kullanılabilir; bu durumda her kaynak istemci IP başlığı verebilir.

```bash
systemctl restart hoodmin.service
```

`listen` ve `trusted_proxies` değişiklikleri yeniden başlatma gerektirir. `public_origin`, tarayıcıdaki genel HTTPS adresi olmalıdır. Arka uç portunu güvenlik duvarında da Nginx'in kaynak IP'siyle sınırlandırın. HTTP arka uç bağlantısını yalnız özel/güvenilir ağda kullanın; güvenilmeyen ağdan geçişte aşağıdaki HTTPS köprüsü veya şifreli özel ağ tercih edilir.

Hoodmin statikleri de sunacaksa genel Nginx'te `nginx-hoodmin-remote.conf` örneğini kullanın. Bu örnek bütün istekleri doğrudan `http://192.0.2.20:3080` adresine iletir. Statikleri Nginx sunacaksa aşağıdaki üçüncü biçimi kullanın.

## Tek statik dizin

Paket, aşağıdaki ağacı root sahipliğinde ve herkesçe okunabilir kurar. Bu dizinde yapılandırma, parola, oturum veya ana anahtar bulunmaz:

```text
/usr/share/hoodmin/web/
├── index.html
└── assets/
    ├── app.css
    ├── spa.js
    └── locales/
        ├── tr.json
        ├── en.json
        └── ar.json
```

Hoodmin de Nginx de bu dosyaları okur. İkili dosya içine gömülü ikinci arayüz yoktur. Nginx ayrı makinedeyse **yalnız bu ağacı** kopyalayın; Hoodmin paketini, CLI'ı, yapılandırmayı veya veritabanını Nginx makinesine kurmanız gerekmez. Arayüz ve arka uç aynı Hoodmin sürümüne ait olmalıdır.

## 1. Hoodmin statikleri sunar

Varsayılan ayar:

```json
"web": {
	"serve_static": true,
	"directory": "/usr/share/hoodmin/web"
}
```

```bash
hoodmin-cli config web --serve-static true
hoodmin-cli config show
```

`deploy/nginx-hoodmin.conf` örneğini kullanın: Nginx bütün istekleri loopback üzerindeki Hoodmin'e iletir. Dosya kopyalamaya gerek yoktur. Veritabanı kullanılamazken Hoodmin arayüzü sunmaya devam eder; API kısa hata döndürür. Hoodmin sürecinin kendisi durmuşsa bu biçimde arayüz de sunulamaz.

## 2. Aynı makinedeki Nginx statikleri sunar

1. [Temel kurulumu](uretim-kurulumu.md) tamamlayın. HTTPS sertifikasını hazırlayın.
2. `deploy/nginx-hoodmin-static.conf` örneğini `/etc/nginx/sites-available/hoodmin` konumuna koyun. `server_name`, HTTP yönlendirmesi ve sertifika yollarını kendi alan adınıza göre değiştirin. Aynı alan adı için önceki yapılandırmayı devre dışı bırakın; örnekler alternatiflerdir.
3. Nginx'in `/usr/share/hoodmin/web` dizinini okuyabildiğini kontrol edin; yazma yetkisi vermeyin.
4. Aşağıdaki komutları çalıştırın:

```bash
nginx -t
systemctl reload nginx
hoodmin-cli config web --serve-static false
```

Dosya kopyalanmaz. Nginx doğrudan paketin dizininden okur. Hoodmin yalnız API ve dinamik VPN adres belirteçlerini sunar. Paket yükseldiğinde arayüz dosyaları da yükselir.

## 3. Ayrı makinedeki Nginx statikleri sunar

Yerleşim:

```text
Tarayıcı → HTTPS → genel Nginx (statik dosyalar)
                        └→ özel ağ HTTP → Hoodmin
```

1. Arka uç makinede Hoodmin'i normal kurun. `public_origin`, tarayıcının kullandığı **genel** HTTPS adresi olmalıdır; arka uç adresi değildir.
2. Yukarıdaki `listen` ve `trusted_proxies` alanlarını ayarlayın; Hoodmin'i yeniden başlatın. Genel Nginx'in bu özel IP/porta erişimini açın; diğer kaynaklara erişim vermeyin. Arka uçta Nginx veya panel TLS sertifikası gerekmez.
3. Genel Nginx makinesinde statik dizini kopyalayın. Örnekteki adresi ve sürümü kendi kurulumunuzla eşleştirin. Komutları genel Nginx makinesinde root olarak çalıştırın:

```bash
install -d -m 0755 /usr/share/hoodmin
scp -r root@ARKA_UC:/usr/share/hoodmin/web /usr/share/hoodmin/web-SURUM
ln -s web-SURUM /usr/share/hoodmin/web
```

Kopyanın hedef sürüm dizini önceden mevcut olmamalıdır. Bu makinede Hoodmin paketi gerekmez. SSH kopyasında yalnız herkese açık statik dosyalar taşınır; `/etc/hoodmin` veya `/var/lib/hoodmin` kopyalanmaz.

4. Genel makinede `deploy/nginx-hoodmin-static-remote.conf` örneğini kullanın. Genel alan adı/sertifikaları ve `proxy_pass` içindeki Hoodmin özel IP/portunu değiştirin.
5. Genel Nginx'te `nginx -t` başarılı olduktan sonra yeniden yükleyin. Arka uçta `hoodmin-cli config web --serve-static false` çalıştırın. Arayüz dosyaları artık Hoodmin tarafından sunulmaz.
6. Genel adreste giriş, sunucu ayrıntısı ve API işlemini sınayın. Başka bir arka uç adresi için ikinci bir tarayıcı oturumu veya CORS açmayın.

Yükseltmede yeni sürümü yeni dizine kopyalayın. Önce eşleşen arka uç sürümünü hazırlayın; sonra genel makinede bağlantıyı tek adımda değiştirin:

```bash
scp -r root@ARKA_UC:/usr/share/hoodmin/web /usr/share/hoodmin/web-YENI_SURUM
ln -s web-YENI_SURUM /usr/share/hoodmin/web.next
mv -Tf /usr/share/hoodmin/web.next /usr/share/hoodmin/web
```

Bu örnekte `web` ilk kurulumdan beri sembolik bağlantıdır. Eski sürüm dizinini bakım sonuna kadar saklayabilirsiniz. Tarayıcı yenilendiğinde yeni dosyaları alır; dosyalara uzun süreli değişmez önbellek uygulanmaz.

## Dinamik yollar ve kesinti davranışı

Nginx örnekleri aşağıdaki yolları arka uca iletir:

- `/api/...`: yönetim, agent, kancalar ve `/api/manage/events` olay akışı.
- `/s/...`, `/f/...`: istemcilere dağıtılan şifreli VPN adres belirteçleri; bunlar statik dosya değildir.
- `/healthz`, `/readyz`: süreç ve uygulama hazırlığı.

Yalnız bilinen arayüz yolları `index.html` alır; doğrudan ayrıntı sayfasını açmak ve yenilemek çalışır. Eksik dosya veya bilinmeyen API yolu HTML iskeletine dönüştürülmez. Hoodmin hazır değilken API 503, durduğunda Nginx 502/504 döndürebilir; statikleri Nginx sunuyorsa arayüz görünür kalır, basit hata gösterir ve yeniden dener. `/healthz` ve `/readyz` statik bir başarı sayfası olarak taklit edilmez.

Her iki biçimde oturum çerezleri HttpOnly/Secure, kaynak doğrulaması (Origin) ve CSRF koruması korunur. Nginx örnekleri CSP, MIME ve önbellek başlıklarını da uygular. Örnekler Nginx'in standart `http` bağlamında, `/etc/nginx/mime.types` yüklenmiş olarak kullanılır. Farklı statik konum gerekiyorsa Nginx `root` ve Hoodmin'in `web.directory` alanını eşleştirin; CLI karşılığı `config web --serve-static true --directory /MUTLAK/YOL` olur.

Örneklerin kurulu kopyaları `/usr/share/doc/hoodmin/examples/` altındadır. Web sunum ayarı veritabanı erişiminden bağımsız okunur; çalışan hizmet normalde birkaç saniye içinde değişikliği alır. Dinleme adresi değişikliği yeniden başlatma gerektirir. `hoodmin-cli config set` mevcut web sunum tercihini korur.

## 4. Ayrı VPS bütün istekleri vekiller

Bu isteğe bağlı bölüm, arka uç bağlantısının da HTTPS olacağı iki Nginx'li yerleşim içindir. Özel ağdaki doğrudan HTTP biçimi için yukarıdaki dinleme ayarı ve `nginx-hoodmin-remote.conf` yeterlidir. Statikler genel Nginx'te, arka uç bağlantısı HTTPS olacaksa `nginx-hoodmin-static-remote-tls.conf` ve `nginx-hoodmin-backend.conf` örneklerini kullanın.

Tarayıcı/agent → genel VPS Nginx → arka uç Nginx → `127.0.0.1:3080` Hoodmin.

Her HTTPS bağlantısında sertifika ve ad doğrulanır. Arka uç için özel CA kullanılıyorsa yalnız o vekil bağlantısına CA dosyası tanımlayın; özel CA anahtarını VPS'e taşımayın. `proxy_ssl_verify off` kullanmayın.

### Kurulum adımları

1. Panel DNS'ini VPS'e yönlendirin ve bu adı kapsayan genel TLS sertifikası hazırlayın.
2. VPS'ten arka uç IP/portuna erişimi açın. Arka uç sertifikasının doğrulanacak DNS adını belirleyin; bağlantı IP'si ile sertifika adı farklı olabilir.
3. VPS'in HTTPS konumunda aşağıdaki başlık/TLS düzenini kendi adreslerinize uyarlayın:

```nginx
location / {
	proxy_pass https://ARKA_UC_IP:443;
	proxy_ssl_server_name on;
	proxy_ssl_name backend.example.com;
	proxy_ssl_verify on;
	proxy_ssl_trusted_certificate /etc/nginx/hoodmin-backend-ca.crt;
	proxy_set_header Host $host;
	proxy_set_header X-Real-IP $remote_addr;
	proxy_set_header X-Forwarded-For $remote_addr;
	proxy_set_header X-Forwarded-Proto https;
	proxy_set_header Connection "";
	proxy_http_version 1.1;
	proxy_buffering off;
	proxy_read_timeout 3600s;
}
```

4. Arka uç Nginx'te **yalnız VPS'in gerçek çıkış IP'sini** güvenilir vekil olarak tanımlayın:

```nginx
set_real_ip_from VPS_CIKIS_IP/32;
real_ip_header X-Real-IP;
```

Arka uçtan Rust'a `X-Forwarded-For $remote_addr` yazılmalıdır. İstemcinin kendi başlığını aynen geçirmeyin; tüm interneti güvenilir vekil saymayın.

5. `/etc/hoodmin/hoodmin.json` içindeki `public_origin` değerini genel HTTPS adresiyle eşleştirip Hoodmin'i yeniden başlatın.
6. Her Nginx'te `nginx -t` başarılı olduktan sonra yeniden yükleyin. Genel `/healthz`, giriş/form gönderimi ve `/api/manage/events` olay akışını kontrol edin.

Genel ve arka uç sertifikalarının ikisinin de yenilemesini izleyin. WAF kullanılıyorsa agent ve yükleme isteklerinin gerçek içerik türlerini koruyun; şifreli düz metni otomatik JSON'a dönüştürmeyin. Ürünün standart veri biçimini vekil güvenlik kuralına göre değiştirmeyin.

Alan adı değişince panel oturumu yeniden açılır. Bağlı VPN sunucularının yönetim kök adreslerini de güncelleyin; çerez ve agent yapılandırması kendiliğinden başka alan adına taşınmaz.

## Hazırlık sırasında arayüz

Hoodmin’in sabit yayımı etkinse (`hoodmin-cli config web --serve-static true`), Nginx bütün istekleri Hoodmin’e iletebilir. Veritabanı veya yükseltme hazırlığı sürerken sayfalar ve sabit dosyalar sunulmaya devam eder. Kullanıcı tema ve dil seçimi bulunan bir hazırlık ekranı görür; ekran beş saniyede bir kontrol edip normal akışa geçer. API’nin hazırlık sırasında döndürdüğü 503 JSON yanıtı tarayıcıya düz bir hata sayfası olarak gösterilmez. Ayrı Nginx statik yayımında da aynı arayüz davranışı geçerlidir.
