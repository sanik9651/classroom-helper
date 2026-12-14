# Бесплатный облачный хостинг (без карты и без включения ПК)

## Почему не Firebase Hosting?
- Обычный **Firebase Hosting** умеет отдавать только статические HTML/JS-файлы — наш Rust-сервер, `pdftotext`, генератор `.docx`/`.pptx` и SQLite там не запустятся.
- **Firebase / Google Cloud Run** умеет запускать `Dockerfile`, но требует привязать банковскую карту (тариф Blaze).

## Лучшие бесплатные варианты БЕЗ привязки карты

### Вариант 1: Render.com (через GitHub, без карты)
1. Залейте папку `classroom-helper` в приватный репозиторий на **GitHub** (в проекте уже есть `Dockerfile` и `render.yaml`).
2. Зайдите на [render.com](https://render.com/) через GitHub → **New → Blueprint** (или **Web Service**) → выберите ваш репозиторий.
3. Render сам соберёт `Dockerfile` и выдаст постоянный `https://...onrender.com` адрес.
4. Откройте его на телефоне, зайдите в **⚙️ Настройки**, выберите провайдер **Google Gemini API** и вставьте бесплатный ключ из [Google AI Studio](https://aistudio.google.com/).

### Вариант 2: Hugging Face Spaces (Docker, без карты, 16 ГБ RAM)
1. Создайте бесплатный Space на [huggingface.co/spaces](https://huggingface.co/spaces) с типом **Docker** (можно **Private**).
2. В настройках Space (или `Variables`) задайте `PORT=7860`.
3. Залейте туда файлы из `classroom-helper` (вместе с `Dockerfile` и `textbooks/`).
4. Space соберёт контейнер и будет доступен с телефона по HTTPS.
