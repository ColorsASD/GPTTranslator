# Ellenőrzési minták

A minták a GPTTranslator 6.1-es változatából, a `11cadcddcb0d8e07bf3c5a41034aad9003b1d3fe` commit ellenőrzéséből származnak. Mindegyikhez mesterséges tesztadat tartozik.

- A `web.json` a `test_webengine.py`, a `test_modern_webengine.py` és a `test_image_recovery_webengine.py` 28 próbája során ténylegesen betöltött 50 HTML-oldalt és az 55 kérés elvárt eredményét tartalmazza. A közös sablonokra az `edits` listát fordított sorrendben kell alkalmazni. A visszaállított HTML SHA-256 értékét minden betöltés előtt ellenőrzi a teszt.
- A `fixture.html` és a `modern_image_fixture.html` a kézi prompt, a gyors chat és a képfeltöltés teljes asztali folyamatának helyi weboldalai. A `hover.html`, a `voice.html` és a `preview.html` a mutató, a médiaengedély és a felületi előnézet külön mintái.
- A `quick-chat-layouts.json` a korábbi `tools/preview_design.py` nyolc ablakméret és állapot mellett mentett eredménye. A próba a panel helyét, méretét és a vezérlők elrendezését is összehasonlítja.
- Az `ocr/` képeit a korábbi `tools/benchmark_ocr.py` készítette. Az `ocr.json` az elvárt szöveget, a 6.1-es program első helyre sorolt olvasatát és annak karakterhibáit tartalmazza. A Rust-próba ugyanazokat a PNG-fájlokat adja a felismerőnek és képenként hasonlítja össze a szerkesztési távolságot.
- Az `ocr-additional.json` további 15 képet ír le. Ezek a felismerés javítása után készültek, a 19 eredeti kép eredményétől független ellenőrzéshez. A régi és az új program ugyanazt a 15 képet kapta.

A futtatás és a mérések részleteit [az ellenőrzési jelentés](../../docs/rust-ellenorzes.md) tartalmazza.
