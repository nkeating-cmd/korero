# Ollama can't see its models

Kōrero shows **"Ollama can't see its models. Its model folder may have changed after an update."** when Ollama is running and answers, but lists no models at all. Your models are usually still on disk: Ollama is looking in the wrong place.

This happened on 15 December 2026 after Ollama updated itself to 0.40.22: the new version no longer follows a Windows *junction* to a model folder on another drive, and Ollama's own **Model location** setting (which wins over the `OLLAMA_MODELS` environment variable) named the junction.

## Fix it

1. Open Ollama from the system tray and choose **Settings**.
2. Under **Model location**, choose the folder that really holds your models (the one with `blobs` and `manifests` inside), for example `D:\model-cache\ollama-models`. Avoid a path that is a junction to another drive.
3. Quit Ollama from the tray and start it again.
4. In a terminal, run `ollama list`. Your models should be listed again.
5. In Kōrero, open **Today**: the Notes model row should be back to normal. Write the notes again from the meeting.

## Keep it from happening again

- Set the user environment variable `OLLAMA_MODELS` to the same real folder, so `ollama serve` started outside the tray app finds it too.
- If you keep `C:\Users\<you>\.ollama\models` pointing at another drive, make it a directory symbolic link (`mklink /D`), not a junction (`mklink /J`). Ollama 0.40.22 reads through a symbolic link but not a junction.

## It isn't this

If Ollama lists *other* models but not the one Kōrero uses, Kōrero says "*model* isn't downloaded in Ollama" instead and offers **Download it**.
