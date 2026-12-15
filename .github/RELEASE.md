# Выпуск Reader

[Publish release builds](https://github.com/lavafrai/fmc-reader/actions/workflows/release.yml)
запускается при публикации GitHub Release. Для ручной проверки выберите **Run workflow**,
ветку и версию, например `v1.0.0`. Оставьте **upload** выключенным.
Проверка собирает выбранный коммит, запускает тесты и nginx, сохраняет файлы
в артефакте `fmc-reader-1.0.0`. Тег и релиз для проверки не нужны.

## Подпись Android

Добавьте в [Actions secrets](https://github.com/lavafrai/fmc-reader/settings/secrets/actions)
четыре секрета с теми же именами, что в maiapp. GitHub хранит секреты отдельно
для каждого репозитория. Чтобы загрузить их через GitHub CLI, выполните в PowerShell

```powershell
$repo = 'lavafrai/fmc-reader'
$key = Read-Host 'Полный путь к файлу JKS или PKCS12'
[Convert]::ToBase64String([IO.File]::ReadAllBytes($key)) | gh secret set ANDROID_KEYSTORE_B64 -R $repo
gh secret set ANDROID_KEYSTORE_PASSWORD -R $repo
gh secret set ANDROID_KEY_ALIAS -R $repo
gh secret set ANDROID_KEY_PASSWORD -R $repo
```

GitHub CLI запросит пароли и псевдоним интерактивно. Если у ключа и хранилища
общий пароль, введите его дважды. При обновлении используйте прежний ключ подписи.
В пробном запуске без хранилища доступен только `-unsigned.apk`. Публикация
без подписи заблокирована. Секреты получает только шаг `apksigner` на отдельном
раннере после сборки. Перед первым релизом сверьте SHA-256 сертификата в логе
с выводом `keytool -list -v -keystore <путь>`.

## Публикация

1. Установите версию в `[workspace.package]` в корневом `Cargo.toml`, обновите
   `Cargo.lock` и проверьте `just test`. Формат версии — `M.m.p`, где старшая
   часть до 999, остальные до 99. Нумерация начинается с 0.0.1.
2. Создайте GitHub Release с тегом этой версии, с префиксом `v` или без него.
   Для повторной загрузки в существующий релиз запустите workflow вручную
   с точным тегом и **upload**. При публикации исходники всегда берутся из тега.
   Файлы с совпадающими именами будут заменены.
3. Проверьте вложения релиза и `SHA256SUMS`. Для 1.0.0 значение Android
   `versionCode` равно 1000000, версия WP2 равна 10000. Обе сборки часов
   используют прежнее имя слота `Reader` и вибрацию клавиатуры.

| Файл для версии 1.0.0 | Назначение |
| --- | --- |
| `fmc-reader-1.0.0.apk` | Подписанный Android APK, arm64-v8a и x86_64 |
| `fmc-reader-1.0.0-haptic.wp2app` | Английский интерфейс |
| `fmc-reader-1.0.0-ru-haptic.wp2app` | Русский интерфейс |
| `fmc-reader-1.0.0-web.tar.gz` | Статические HTML, CSS, JS и Wasm |
| `fmc-reader-1.0.0-store.tar.gz` | [Обёртка FMC Apps Store](../store/README.md) с закреплённым коммитом |

В GHCR появляется образ nginx для Linux amd64 с тегом версии без `v`.
Тег `latest` обновляется только для релиза, который GitHub считает последним стабильным.
После первой публикации проверьте видимость пакета в GHCR. Локальный запуск

```sh
docker run --rm -p 127.0.0.1:8173:80 ghcr.io/lavafrai/fmc-reader/fmc-reader-web:1.0.0
```

Для Web Bluetooth откройте [локальную страницу](http://127.0.0.1:8173/)
или настройте HTTPS на внешнем прокси.
