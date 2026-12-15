# Перенос на Hugging Face Spaces (бесплатно, без карты, не сбрасывает базу при обычном простое)

1. Зайдите на [huggingface.co/new-space](https://huggingface.co/new-space) (создайте аккаунт, если ещё нет).
2. Заполните:
   - **Space name:** например `classroom-helper`
   - **Select the Space SDK:** выберите **Docker** (Blank)
   - **Visibility:** **Private** (чтобы доступ был только у вас!)
3. Нажмите **Create Space**.
4. Привяжите ваш Space к локальной папке и запушьте код (или подключите GitHub):
   ```bash
   cd /home/sanik/classroom-helper
   git remote add hf https://huggingface.co/spaces/<ВАШ_НИК>/classroom-helper
   git push hf main
   ```
   *(Если попросит пароль — вставьте Access Token с правом `Write` из `huggingface.co/settings/tokens`.)*
5. Чтобы ключи и вход в Google никогда не слетали даже при полной пересборке контейнера, добавьте в **Space → Settings → Variables and secrets**:
   - `GEMINI_API_KEY`
   - `AI_MODEL` (например `gemini-3.8-flash`)
   - `BACKUP_API_KEY` (если используете OpenRouter)
   - `GOOGLE_CLIENT_ID` и `GOOGLE_CLIENT_SECRET`
   - `GOOGLE_REFRESH_TOKEN`
6. В **Google Cloud Console → Credentials** добавьте Redirect URI вашего Space:
   `https://<ВАШ_НИК>-classroom-helper.hf.space/oauth2callback`
