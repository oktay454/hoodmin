# VPN sertifikasını AutoSign ile yönetme

AutoSign, VPN sunucusunun Let's Encrypt sertifikasını alır ve yeniler. Panelin Nginx HTTPS sertifikasını değiştirmez. Bu ekranı sahip veya yönetici yapılandırabilir.

## Ön koşullar

- ACME istemcisi Rust içinde yerleşiktir; Hoodmin veya VPN makinesinde Certbot kurulmaz. Hoodmin, sistemin güvenilir sertifika deposuyla Let’s Encrypt’e HTTPS üzerinden erişebilmelidir.
- VPN sunucusu Hoodmin'e bağlı ve çevrimiçi olmalıdır.
- Kullanılacak FQDN'in DNS kayıtları VPN sunucusuna gitmelidir; IP adresi veya joker alan adı kabul edilmez.
- İnternetten TCP 80, VPN sunucusunun HTTP-01 dinleyicisine ulaşmalıdır. NAT/güvenlik duvarı ve varsa IPv6 yolunu kontrol edin.
- Aynı VPN sertifikasını başka bir Certbot zamanlayıcısı yönetmemelidir. Panelin kendi HTTPS yenilemesi ayrı kalır.

## Adım adım kullanım

1. **Sunucular → sunucu → Sertifikalar → Otomatik sertifika (AutoSign)** bölümünü açın.
2. VPN alan adını ve sertifika otoritesi iletişim e-postasını girin.
3. Önce **Test CA** seçeneğiyle doğrulamayı deneyin. Alan adı/e-postanın Let's Encrypt'e gönderilmesini, hizmet koşullarını ve işlemin etkisini okuyup onaylayın.
4. Etkinleştirip **Kaydet ve kontrol et** düğmesine basın. Durum ve son hata alanlarını izleyin.
5. Test başarılı olunca test seçimini kaldırarak gerçek CA için aynı onaylarla kaydedin. Test sertifikası güvenilir değildir ve VPN sunucusuna uygulanmaz.
6. Gerçek işlem tamamlanınca sertifika bitişini ve sunucunun yapılandırma onayını kontrol edin. Geçerli PFX varsayılan VPN sertifikası olur.
7. Önceden verilmiş VPN anahtarlarının parmak izini adres yayımıyla yenileyin; yayım kullanılmıyorsa anahtarları yeniden paylaşın.

## Yenileme ve durum

Durum ekranında son deneme/başarı, sertifika bitişi ve sonraki kontrol UTC olarak gösterilir. En geç 12 saatte bir kontrol yapılır. Yenileme zamanı, CA’nın ACME yenileme bilgisi (ARI) penceresinden rastgele seçilip saklanır; ARI alınamazsa sertifika ömrünün üçte ikisinde yenilenir. Yaklaşan yenileme zamanı daha erkense kontrol de öne alınır. Değişmeyen sertifika yeniden eklenmez. Hatalı işler 12 saat sonra tekrar kontrol edilir; CA daha uzun `Retry-After` bildirirse bu süre beklenir. Elle tekrar en erken beş dakika sonra yapılabilir.

Çalışan iş düzenlenemez. Devre dışı bırakmak sonraki kontrolleri durdurur; son sertifikayı, CA hesabını veya kayıtlı özel anahtarları silmez. Görevler veritabanında kalıcıdır. Yarıda kalan işin 20 dakikalık kirası dolunca yeniden alınması mümkündür; tek sertifika işlemi en fazla 12 dakika sürer. Hesap ve talep adresi işlem boyunca kaydedilir; yeniden başlatmada kayıtlı talep sürdürülür. Geçersiz veya artık bulunamayan talepler sonraki denemede yenilenir.

HTTP-01 doğrulamasında önceki dinleyici durumu saklanır. Sertifika alındıktan sonra, PFX sunucuya uygulanmadan önce dinleyici geri yüklenir ve yalnız o işe ait geçici token kaldırılır. Eşzamanlı yapılandırma değişikliği varsa mevcut dinleyici ayarı korunur ve durum mesajında belirtilir; bu durum uygulanmış sertifikayı başarısız saydırmaz. Diğer ayarlar ve başka doğrulama kayıtları değiştirilmez. Önceki bir denemede sertifika alınmışsa kayıtlı sertifika yeniden kullanılır; yeni sertifika talebi oluşturulmaz.

## Hesap, anahtarlar ve sınırlar

ACME işlemleri ayrıcalıksız `hoodmin` hizmetinde çalışır. Hesap anahtarı, devam eden talebin adresi/özel anahtarı ve son sertifika zinciri, kiracı ve iş kimliğine bağlı AES-256-GCM ile PostgreSQL’de şifrelenir. API/HTML yanıtlarında bu sırlar gösterilmez. Ana anahtar döndürme (key rotation) bu kayıtları da kapsar. Kurtarma için hem veritabanı hem `/var/lib/hoodmin/master.key` gerekir. [Yedekleme](yedekleme.md).

Test ve gerçek CA hesapları ayrıdır; e-posta değişikliği mevcut hesabın iletişim adresini günceller. Alan adı, e-posta veya CA değişirse ilgili sertifika talebi yeniden hazırlanır. Her VPN sunucusu için tek FQDN ve HTTP-01 desteklenir. CA e-posta kaydı ayrı bir alarm kanalı değildir. AutoSign hata/iyileşme bildirimi için [Bildirimler](isletim-politikalari.md#bildirim-kanalı-oluşturma) bölümünde kanal tanımlayın.

Certbot tabanlı eski kurulumlarda mevcut `/var/lib/hoodmin/acme/` ağacı korunur. Eşleşen sertifika ve özel anahtar ilk kontrolde şifreli veritabanına alınır; yalnız yükseltme nedeniyle yeniden sertifika istenmez. İlk yenilemede yerleşik ACME hesabı oluşturulur; eski Certbot hesap anahtarı aktarılmaz. Geçiş ve yedek doğrulanmadan bu ağacı silmeyin. Hoodmin, sistemdeki Certbot paketini veya panelin bağımsız HTTPS yenilemesini kaldırmaz/değiştirmez.

## API

`GET/POST /api/manage/servers/{id}/autosign` aynı kiracı/rol/onay kurallarını uygular. POST alanları: `version` (ilk oluşturmada yok), `domain`, `email`, `staging`, `enabled`, `confirmed`, `agree_tos`. Yanıt hesap anahtarı veya doğrulama sırrı içermez. [Yönetim API'si](yonetim-api.md).
