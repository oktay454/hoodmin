# Hoodmin elkitabı

Hoodmin, VpnHood VPN ortamının yönetim panelidir. Genel amaçlı sunucu, sanal makine veya kapsayıcı yönetimi sağlamaz. VPN sunucusunu resmî kurucuyla kurar; VPN ayarlarını, kullanıcı erişimini ve sertifikaları yönetir.

## İçindekiler

1. [Kurulum ve ilk giriş](#kurulum-ve-ilk-giriş)
2. [Menüler ve kavramlar](#menüler-ve-kavramlar)
3. [İlk VPN sunucusunu bağlama](#ilk-vpn-sunucusunu-bağlama)
4. [VPN erişimi verme](#vpn-erişimi-verme)
5. [Profiller ve gruplar](#profiller-ve-gruplar)
6. [Sertifikalar ve adres yenileme](#sertifikalar-ve-adres-yenileme)
7. [Ekip ve otomasyon](#ekip-ve-otomasyon)
8. [Günlük işletim](#günlük-işletim)
9. [Arayüz ve diller](#arayüz-ve-diller)
10. [Hesap güvenliği: TOTP ve geçiş anahtarları](hesap-guvenligi.md)

## Kurulum ve ilk giriş

1. [Debian kurulum kılavuzunu](uretim-kurulumu.md) izleyin. Panel için bir HTTPS alan adı, VPN sunucusu için ayrı bir bağlantı adresi kullanın.
2. İlk sahip hesabının e-postası ve parolası panelin kurulduğu makinede `/root/hoodmin-first-owner.json` dosyasındadır. Bu dosyayı yalnız güvenilir root oturumunda okuyun. Tarayıcıdan indirme bağlantısı veya ortak varsayılan parola yoktur.
3. Panelin HTTPS adresinden giriş yapın. **Hesabım** bölümünde parolanızı değiştirin. Parola değişikliği tüm açık panel oturumlarınızı kapatır; VPN anahtarlarınızı değiştirmez.
4. Üst çubuktaki dil seçiciden Türkçe, English veya العربية seçin. Güneş/ay düğmesi açık ve koyu temayı değiştirir. Tercihler tarayıcıda saklanır; Arapçada yerleşim sağdan sola döner.
5. Yöneticiyseniz **Hesabım → Çalışma alanı** alanından kuruluş adını düzenleyin.

Hizmet henüz hazır değilse **Hoodmin hazırlanıyor** ekranı açılır. Hazırlık arka planda sürer; ekran beş saniyede bir kontrol eder ve hazır olduğunda giriş veya açık sayfanıza devam eder. Bu sırada dil ve tema seçimini kullanabilirsiniz. [Hazırlık ve yükseltme işleyişi](yukseltme.md).

Panel hesapları yönetim içindir. VPN kullanıcısının bağlanması için panel hesabı açmanız gerekmez; ona bir VPN erişim anahtarı verirsiniz.

## Menüler ve kavramlar

| Bölüm | Kullanım |
|---|---|
| Genel bakış | VPN sunucularının durumu, oturum ve trafik özeti; sık kullanılan işlemlere erişim. |
| Sunucular | VPN sunucusu ekleme/düzenleme, kurulum, dinleyici/ağ ayarları, gruplar ve sertifikalar. |
| Erişim anahtarları | Tekli/toplu `vh://` anahtar, hız/cihaz/kota/süre sınırları ve erişim profilleri. |
| VPN oturumları | Bağlı VPN oturumlarını inceleme ve yetkiniz varsa sonlandırma. |
| Raporlar | Zaman/sunucu filtreli CPU, bellek, oturum, hız ve bildirilen ülkeye göre cihaz sayıları. |
| Denetim kaydı | Yönetim işlemlerinin kaydı; uygulama bu kayıtları değiştiremez/silemez. |
| Panel kullanıcıları | İnsan üyelerin rolleri ve erişimi; botlar ve API anahtarları. |
| Hesabım | Panel parolası ve yetkiniz varsa çalışma alanı adı. |

**Kiracı (tenant)** bir kuruluşun çalışma alanıdır. Sunucu, grup, profil ve anahtarlar bu alana aittir. Başka kiracının sunucusuna erişim verilmez; kiracılar arasında ortak VPN havuzu yoktur.

**Sunucu profili**, VPN dinleyici/ağ/oturum ve kapasite ayarlarını içerir. **Erişim profili**, kullanıcı anahtarının hız, kota, süre ve cihaz sınırlarını belirler. Bunlar farklı amaçlara hizmet eder.

Soru işareti düğmeleri ilgili alanın açıklamasını açar. Escape ile kapatabilirsiniz. Bir yapılandırmayı kaydetmek veritabanına kayıttır; VPN sunucusunun uygulama onayını da kontrol edin.

## İlk VPN sunucusunu bağlama

1. VPN makinesinin dış IP adresini veya FQDN'ini ve kullanılacak TCP portunu belirleyin. İlgili güvenlik duvarı/NAT yolunu açın. UDP ve QUIC kullanacaksanız kendi dinleyici portlarını da yönlendirin. Panelin HTTPS portuyla aynı makinede aynı IP/port üzerinde iki hizmet dinleyemez.
2. **Sunucular → Sunucu ekle** bölümünde adı, **VPN adresi (DNS veya IP)**, TCP portu ve isteğe bağlı grubu girin. Buradaki adres panelin değil, VPN istemcisinin bağlanacağı adrestir.
3. Kaydettiğinizde bağlantı ayarı ve kurulum seçenekleri gösterilir. İçerik sunucuya özel sırlar taşır; herkese açık paylaşmayın.
4. Bir kurulum yöntemi seçin:
   - **Linux: elle komut:** **Kurulum komutu** alanındaki **Kopyala** düğmesini kullanıp komutu VPN makinesinde **Bash kabuğunda root olarak** çalıştırın. Komut doğrudan `bash <(wget -qO- ...)` biçimindedir; resmî hazır VpnHood kurucusunu indirir. Bu alan hem sunucu eklendikten sonra hem de **Sunucular → Kurulum** sayfasında bulunur; komutu yeniden görmek için bağlantı kimliğini yenilemeniz gerekmez.
   - **SSH:** hedef adres/port/kullanıcı ve doğrulanmış SHA-256 SSH sunucu parmak izini girin. Parola veya özel anahtar kullanın; gerekiyorsa sudo parolası verin. Parmak izini hedefteki güvenilir konsoldan veya yöneticinizden alın; eşleşmediğinde kurulumu zorlamayın.
   - **Mevcut kurulum:** **Mevcut kurulum için appsettings.json** bölümünü açıp JSON'u sunucunun `storage/appsettings.json` ayarlarıyla birleştirin; gerekli sunucu hizmeti yeniden başlatmasını yapın.
5. SSH kullanıyorsanız iş durumunu ve temizlenmiş günlüğünü izleyin. Kesilen bir kurulum işi kendiliğinden tekrar çalıştırılmaz; hedefin durumunu inceleyip yeniden başlatın.
6. Sunucu sürümüne göre panelin `/api/agent/` veya `/api/tower/` yoluna HTTPS üzerinden bağlandığında durum ekranını kontrol edin. Kurulumda yalnız kök panel adresini verin; bu yolu VpnHood kendisi seçer. Çevrimiçi toleransı en az 90 saniye veya bildirim aralığının üç katıdır; bu gösterge gerçek istemci bağlantı sınamasının yerini almaz.
7. Sunucuyu düzenleyerek IP/FQDN, duyurulan TCP portu, ad, grup ve bakım durumunu değiştirebilirsiniz. Duyurulan portu değiştirmek dinleyici ve NAT kuralını kendiliğinden değiştirmez. Önceden verilmiş anahtarları adres yenileme veya yeniden paylaşma ile güncelleyin.

**Bağlantı kimliğini yenile**, sunucunun panelle konuştuğu kimliği hemen geçersizleştirir. Onay ekranını okuyun; yeni ayarı VPN sunucusuna uygulayana kadar haberleşme durur. Bu işlem VPN erişim anahtarını değiştirmez.

### Sunucuyu silme

Sahip veya yönetici, **Sunucular** listesindeki ya da sunucu ayrıntısının üst kısmındaki **Sunucuyu sil** düğmesini kullanır. Onay ekranında silinecek sunucunun adını tam olarak yazın. Sunucu kaydı, bağlı VPN erişim anahtarları, bu anahtarlara ait oturum geçmişi ve sunucuya özel kurulum/sertifika kayıtları tek işlemde silinir. Denetim kayıtları korunur. Sunucudaki VpnHood yazılımı kaldırılmaz; makineye veya SSH'ye komut gönderilmez.

Devam eden kurulum/sertifika işlemi varsa önce tamamlanmasını bekleyin. Sunucu bir grup adresi yayımının başlangıç sunucusuysa önce **Sunucu grupları → Harici yayım** bölümünden ilgili hedefi kaldırın. Operatör ve salt okunur roller sunucu silemez.

## VPN erişimi verme

1. **Erişim anahtarları** bölümünde sunucuyu seçin.
2. Ad/önek ve adet girin; bir işlemde 1–100 anahtar oluşturulur.
3. Bir erişim profili seçin veya formdaki cihaz, trafik ve süre sınırlarını belirleyin. Trafik kotası GiB'dir; 0 sınırsızdır. Son tarih boşsa kesin bitiş tarihi yoktur. Zamanı saat dilimi içeren ISO 8601 biçiminde yazın.
4. Oluşturulan `vh://` anahtarını yetkili VPN kullanıcısına güvenli yoldan iletin; resmî VpnHood istemcisine aktarın.
5. İlk bağlantıda **VPN oturumları** ve kullanım sayaçlarını kontrol edin.
6. Gerektiğinde anahtar politikasını düzenleyin veya seçili anahtarları topluca iptal edin, etkinleştirin, kota/süre değiştirin. Onay metnini okuyun; değişiklik etkin bağlantıları etkileyebilir.

Cihaz sınırı aynı anahtarı eşzamanlı kullanabilecek farklı cihazları sınırlar; panel üyesi sayısını sınırlamaz. Profilde toplam kota, dönemlik kota, ilk kullanımdan başlayan ömür ve kesin son tarih ayrı kurallardır. Dönem süresini açıkça seçin; aylık takvim sıfırlaması varsayılmaz.

## Profiller ve gruplar

1. **Sunucu profilleri** bölümünde ortak VPN ayarlarını oluşturun. Gelişmiş alanlar kaynak sözleşmesinin türlerini kullanır; bilinmeyen alanlar reddedilir.
2. İsterseniz seçili sunuculara tek seferlik uygulayın. Sürekli yönetim için bir gruba atayın.
3. **Sunucular → grup → Grup sunucu profili** bölümünde profili seçip etkiyi onaylayın. Mevcut, yeni ve gruba taşınan sunucular profili alır. Bağlı profil kaydı bütün ilgili grupları etkiler.
4. VPN sunucularının uygulama sürümünü ve dinleyici durumunu kontrol edin. Çevrimdışı üye ayarı yeniden bağlandığında alır.
5. **Erişim profilleri** bölümünde anahtar politikalarını oluşturun. Grup erişimi (`farmAccess`) açıksa yalnız aynı kiracı ve grubun uygun sunucuları arasında yönlendirme yapılır; konum, kapasite ve göreli güç seçimde kullanılır.

Grup profilinden ayrılmak son ayarları geri almaz. Tekil ayar değişikliği yapılabilir; sonraki bağlı profil kaydı onu ezebilir. [Ayrıntılı davranış](grup-sunucu-profili.md).

## Sertifikalar ve adres yenileme

- **Sunucu → Sertifikalar:** özel anahtarlı PFX dosyasını parolasıyla yükleyin. DNS adı, geçerlilik ve anahtar eşleşmesi denetlenir. Son geçerlilik, tarayıcınızın yerel saat diliminde `YYYY/MM/DD HH:mm:ss` biçimindedir. Varsayılan sertifika değişimini onaylayın ve sunucunun uygulama durumunu izleyin.
- **Otomatik sertifika (AutoSign):** [adım adım kılavuzu](autosign.md) izleyin. VPN alan adı ve dış TCP 80 doğrulama yolu gereklidir. Panelin HTTPS sertifikası ayrı yönetilir.
- **Grup sertifikası:** ortak PFX mevcut/yeni/taşınan üyelere dağıtılır. Üyelikten çıkmak daha önce dağıtılmış özel anahtarı geri çekmez.
- **Grup adresi yayımı:** ilk sunucuya ulaşılamadığında uygun canlı üyenin adresinin yenilenmesini sağlar. Yeni grup erişimli anahtarlar yenileme URL'sini içerir; eski anahtara URL sonradan eklenmez.
- **Harici adres yayımı:** dosya/CDN için HTTPS PUT/POST veya form yüklemesi yapılandırılır. Yükleme ve okuma adresleri ayrıdır. [Hedef oluşturma ve sır yönetimi](harici-adres-yayimi.md).

Sertifika/adres değişince eski anahtarların parmak izini ve adresini güncelleyin. Yayım kullanmıyorsanız anahtarı yeniden paylaşın. Bir sunucu kimliği veya VPN sırrı, diğer kiracılarla ortaklaştırılmaz.

## Ekip ve otomasyon

| Rol | Görev |
|---|---|
| Sahip (owner) | Yönetici işlemleri ve sahip atama; son etkin sahip korunur. |
| Yönetici (admin) | Ekip, bot, çalışma alanı ve VPN yönetimi; AutoSign ayarları. |
| Operatör (operator) | VPN sunucusu, grup, profil, anahtar, sertifika ve oturum işlemleri; ekip/bot yönetemez, AutoSign ayarlarını değiştiremez. |
| Erişim anahtarı yazarı (token_writer) | VPN anahtarları/erişim profilleri ve oturum kapatma; sunucu ayarını değiştiremez. |
| Salt okunur (viewer) | Liste ve durum; erişim sırlarını indiremez, değişiklik yapamaz. |

**Panel kullanıcıları** bölümünden insan üye ekleyin; e-posta davet hizmeti yoktur, hesabı oluşturup ilk bilgileri güvenli iletin. **Botlar ve API anahtarları** bölümünde otomasyon için uygun rol ve 1–365 günlük süre seçin. Bot anahtarı yalnız oluşturulurken gösterilir. Süre bitmeden yenisini oluşturun ve eskisini iptal edin. Bot, parola ile giriş yapamaz veya sahip rolü alamaz. [JSON API başvurusu](yonetim-api.md).

Ödüllü reklam doğrulaması yalnız güvenilir sunucunun kimlikli bildirimiyle çalışır; istemci bildirimi tek başına ödül vermez. Hazır reklam ağı veya ödeme sistemi entegrasyonu değildir.

## Günlük işletim

1. **Genel bakış** ve **Raporlar** ile çevrimdışı üyeleri, kapasiteyi ve kullanım eğilimini izleyin. Ülke bilgisi bildirilen değerdir; bağımsız IP konumlandırması yapılmaz.
2. **Denetim kaydı** ile yönetim değişikliklerini inceleyin. İzleme günlüğünü erişim anahtarı, parola veya PFX paylaşma kanalı olarak kullanmayın.
3. [Yedekleme](yedekleme.md) düzenini kurun; ayrı makinedeki şifreli kopyayı ve kurtarma anahtarını düzenli doğrulayın. Saklama süresini ve disk kullanımını ayrıca yönetin.
4. [Yükseltme kılavuzunu](yukseltme.md) uygulayın. Ana anahtarı ve JSON yapılandırmasını koruyun; VPN sürümünü kontrollü güncelleyin.
5. Sertifika durumunu ve AutoSign hatalarını kontrol edin. E-posta alanı, harici alarm hizmeti kurulduğu anlamına gelmez.
6. Hata durumunda [sorun giderme kılavuzunu](sorun-giderme.md) kullanın.

## Bildirimler ve işletim

**Bildirimler** menüsünde webhook/SMTPS kanalı oluşturun, sınayıp son gönderimleri kontrol edin. Anahtar döndürme ve yedek saklama panel makinesinde root yetkili `hoodmin-cli` ile yönetilir. [Adım adım işletim politikaları](isletim-politikalari.md).

## Arayüz ve diller

Dil ve tema tercihi tarayıcıda saklanır. Arapça arayüz sağdan sola (RTL) yerleşir. Oturum çerezi HttpOnly ve Secure olarak saklanır. E-posta, sırlar, kaynak adları ve JSON anahtarları çevrilmez.

Genel kullanım saatleri İstanbul saatine (UTC+03) göre gösterilir. AutoSign ve harici yayım zamanları UTC olarak etiketlenir. Tarih alanları API'ye saat dilimli ISO 8601 değeri gönderir.

Arayüz `/` adresinde açılır. `/servers` sunucuları, `/access-keys` VPN anahtarlarını, `/account` hesabınızı açar. Tarayıcı ekranları JavaScript ile oluşturur. API kesintisinde kısa bir durum mesajı gösterip bağlantıyı tekrar dener. [Web sunumu](web-sunumu.md).

ACME bütünleşmesinin teknik gerekçesi: [Yerleşik ACME istemcisi seçimi](acme-kitapligi.md).

Erişim anahtarı oluşturduğunuzda her anahtarın adı, kimliği ve kopyalanabilir bağlantısı ayrı kartta gösterilir. Birden fazla anahtar için **Tüm anahtarları kopyala** kullanılabilir. Geçerli menü ve sunucu/grup sekmesi renk ve belirgin kenarlıkla işaretlenir.

## Kayıt silme ve erişim kodları

Erişim anahtarlarının **Sil** düğmesi ve toplu işlemlerde **Kalıcı sil** seçeneği vardır. Silme; erişim anahtarını, buna ait erişim kodlarını, cihaz kayıtlarını ve oturum geçmişini kalıcı kaldırır. Sunucu mevcut bağlantıyı sonraki oturum denetiminde sonlandırır. Kaydı saklayarak erişimi durdurmak için **İptal et** kullanın. Denetim kaydı korunur.

**Erişim kodları** ayrı bir kullanım biçimidir. Kod, tek başına VPN sunucusunun adresini içermez. Önce aynı çalışma alanına ait uygun `vh://` VPN profilini istemciye ekleyin. İstemci/profil kod girişini destekliyorsa kodu o alana girin; bağlanılan sunucu hedef anahtarla aynı sunucuya veya izin verilen aynı gruba ait olmalıdır. Profilin istemci politikası ve uygulama özellikleri bu seçeneği sunmalıdır. Kod girişini desteklemeyen istemcide **Anahtarı göster** veya **İndir** kullanılır. Kodun hedef anahtarının kota, süre ve erişim sınırları uygulanır.

Kod yalnız oluşturulduğunda gösterilir. Mevcut kod sayısı aynı pencerede görünür; **Tüm erişim kodlarını iptal et** yalnız o anahtara bağlı kodları geçersiz yapar, anahtarı silmez ve kurulmuş oturumları kapatmaz. Kullanıcı erişimini tamamen durdurmak için anahtarı iptal edin veya silin.

Oluşturulan profiller, boş sunucu grupları, botlar ve bildirim kanalları ilgili listelerden silinebilir. Erişim profili silinince mevcut anahtarların uygulanmış politikaları korunur. Gruba bağlı sunucu profilini silmeden önce grupta **Bağımsız** seçin. Kullanıcı **Kaldır** işlemi bu çalışma alanı üyeliğini ve panel oturumlarını kaldırır; denetim geçmişi ve diğer alanlardaki üyelikleri korunur. Son etkin sahip/yönetici ve kendi üyeliğiniz korunur.

Sertifikalarda **Sil** vardır. Sunucunun varsayılan veya son sertifikasını silmeden önce başka bir sertifikayı varsayılan yapın. Grup sertifikasını kaldırmak, daha önce üye sunuculara uygulanmış kopyaları silmez; yalnız grubun dağıtım kaydını kaldırır. Devam eden bildirim veya bağlı kaynaklar silmeyi engelliyorsa arayüz tamamlanması gereken adımı açıklar.
