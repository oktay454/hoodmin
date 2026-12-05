# Hoodmin hesap güvenliği

Bu ayarlar Hoodmin yönetim hesabına aittir; VPN erişim anahtarı veya VPN istemcisi hesabı oluşturmaz. **Hesabım → Hesap güvenliği** bölümünden kendi hesabınızı yönetirsiniz. Botlar bu bölüme erişemez.

## TOTP kurulumu

1. **TOTP kur** düğmesine basın ve mevcut parolanızı doğrulayın.
2. Doğrulama uygulamanızla karekodu tarayın. Tarayamıyorsanız **Kurulum anahtarı** değerini elle ekleyin. Algoritma SHA-1, kod uzunluğu 6 hane, süre 30 saniyedir.
3. Uygulamanızın ürettiği kodu beş dakika içinde Hoodmin'e girin. Kod doğrulanmadan TOTP etkinleşmez.
4. Bir kez gösterilen on kurtarma kodunu güvenli ve çevrimdışı bir yerde saklayın. Her kod yalnız bir kez kullanılabilir. Aynı kabul edilmiş TOTP zaman adımı da tekrar kullanılamaz.

Sonraki parola girişlerinde doğrulama uygulamasından kod veya bir kurtarma kodu gerekir. Kurtarma kodları büyük/küçük harf ayrımına duyarlıdır. Sunucu ve telefon saatlerini doğru tutun; Hoodmin en fazla bir önceki/sonraki 30 saniyelik adımı kabul eder.

Parola değişikliği de TOTP açıksa geçerli TOTP veya kurtarma kodu gerektirir. **Kurtarma kodlarını yenile** önceki kodların tümünü geçersiz yapar. **TOTP kapat** için parola ile geçerli TOTP veya kurtarma kodu gerekir. Güvenlik değişiklikleri, işlemin yapıldığı oturum dışındaki panel oturumlarını kapatır. Kurulum anahtarını veya kurtarma kodlarını destek talebine, e-postaya ya da günlüğe eklemeyin.

## Geçiş anahtarları (passkeys)

1. Panelin kalıcı HTTPS alan adından giriş yapın; **Hesabım → Geçiş anahtarları → Geçiş anahtarı ekle** yolunu açın.
2. Cihazı tanıyacağınız bir ad verin. Mevcut parolanızı ve TOTP etkinse doğrulama kodunuzu girin.
3. Tarayıcının sunduğu cihaz, parola yöneticisi veya güvenlik anahtarıyla kayıt işlemini tamamlayın. Cihazın PIN veya biyometrik kullanıcı doğrulaması gereklidir.
4. Sonraki girişte e-posta adresinizi yazıp **Geçiş anahtarıyla giriş** seçeneğine basın. Bu yöntem, kullanıcı doğrulaması yapan geçiş anahtarıyla parola/TOTP akışına alternatif giriş sağlar.

En fazla on geçiş anahtarı kaydedilebilir. Kullanmadığınız anahtarı **Sil** ile kaldırın; parola ve etkinse ikinci doğrulama yeniden istenir. Gizli anahtar Hoodmin'e gönderilmez. Alan adı değişirse yeniden kayıt gerekebilir. Tarayıcı veya cihaz WebAuthn desteklemiyorsa parola ve varsa TOTP/kurtarma kodu ile giriş kullanılabilir. Geçiş anahtarları bot API belirteçlerinden farklıdır.

## Komut satırından giriş

Parolayı ve o anki TOTP veya kurtarma kodunu ayrı, 0600 izinli dosyalarda tutun:

```bash
hoodmin-cli api --origin https://hoodmin.example.com login --email owner@example.com --password-file /root/hoodmin-password --code-file /root/hoodmin-code
```

TOTP kapalıysa `--code-file` gerekmez. Kod dosyası doğrulama uygulamasından üretilmiş güncel kodu içerir; TOTP kurulum anahtarını içermez. WebAuthn için tarayıcı/cihaz doğrulaması gerekir. Diğer güvenlik işlemleri de `hoodmin-cli api get/post` ile aynı API üzerinden yapılabilir.

## Tüm doğrulayıcılar kaybolduysa

Önce kayıtlı başka bir geçiş anahtarını veya kullanılmamış kurtarma kodunu deneyin. Geçiş anahtarıyla giriş yapabilseniz de TOTP ayarını değiştirmek için mevcut TOTP veya kurtarma kodu gerekir. Bu kodların tümü kaybolduysa Hoodmin makinesindeki güvenilir root oturumundan:

```bash
hoodmin-cli auth-reset --email owner@example.com --confirmed
```

Bu işlem hesabın TOTP ayarını, kurtarma kodlarını, geçiş anahtarlarını, bekleyen doğrulamaları ve tüm panel oturumlarını kaldırır; mevcut parolayı değiştirmez. Yeniden girişten sonra TOTP ve geçiş anahtarlarını tekrar kurun. İşlem denetim kaydına yazılır. Web arayüzündeki başka bir yönetici bu kurtarma komutunu çalıştıramaz.

## Verilerin korunması

TOTP sırları Hoodmin anahtar halkasıyla şifrelenir ve anahtar döndürmeye dahildir. Kurtarma kodlarının yalnız özetleri saklanır. WebAuthn sınama verileri sunucuda tutulur; beş dakika geçerlidir ve bir kez kullanılabilir. Alan adı/origin, imza ve kullanıcı doğrulaması denetlenir. Güvenlik ayarları değişince bekleyen WebAuthn işlemleri geçersiz olur. Hesap güvenliği verileri, normal veritabanı ve anahtar yedeğinin parçasıdır.
