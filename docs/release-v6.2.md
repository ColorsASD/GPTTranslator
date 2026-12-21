# A v6.2 kiadás ellenőrzése

Az ellenőrzés 2026. december 21-én történt.

A kiadás neve GPTTranslator v6.2. A program és az EXE Windows-verzióadatai 6.2-t jelölnek. A korábbi Python-alkalmazás Rust nyelven készült el, a Qt 6 felület natív C++ kötést használ. A ChatGPT-oldal automatizálása és JavaScript-tesztjei a [v6.1 kiadás](release-v6.1.md) óta változatlanok.

## Ellenőrzési eredmények

| Ellenőrzés | Eredmény |
| --- | --- |
| Rust-tesztek | 91/91 sikeres, 83 alapértelmezett és 8 külön indított próba |
| JavaScript regressziók | 69/69 sikeres |
| Fordíthatóság, formázás és szintaxis | Külön kibontott forrás, üres Cargo-kimeneti mappa, `cargo fmt`, `cargo clippy` és `node --check` sikeres |
| Csomagolt forrás, ikon, Windows-névadatok és futtatókörnyezet | 119/119 forrásfájl, 66/66 beágyazott fájl és az ikon mind a tíz mérete egyezett |
| Fejlesztői alkalmazás öntesztje | 57/57 sikeres |
| Offline EXE-önteszt | 57/57 sikeres, 316 gyorschat-ciklus, 206,748 másodperc |
| Qt WebEngine | 50 helyi oldal, 32 sikeres kérés és 23 előre várt hiba egyezett a 6.1-es eredménnyel |
| Csomagolt RapidOCR és Windows OCR | Mindkét motor az elvárt `Hello gamer` mintaszöveget adta |
| Felületi előnézet | 8/8 gyorschat-elrendezés, 13/13 egyező képméret, képenként 99,01–99,92% azonos képpont |
| Verziózott Windows-alkalmazás | Indítás, kicsinyítés, visszaállítás, második példány, GPU-újraindítás és kilépés sikeres |

Az EXE mérete 148 077 056 bájt, a v6.1 kiadásban szereplő 381 681 788 bájtos fájlnál 61,2%-kal kisebb. A `GPTTranslator-v6.2.exe` SHA-256 ellenőrzőösszege az alábbi.

```text
e0ccfeb5a6312f82a7c2c8936bae3b9f0a9ddfddc0aa583384091dc00bb69506
```

A források ellenőrzése a Gitből külön kibontott állományokra is kiterjedt. A kiadási fordításkor a Rust-függőségek hibaszövegeiben a helyi gép könyvtárnevei helyett semleges elérési utak szerepelnek. Az önálló indítási próba során egy ékezetes, szóközt tartalmazó mappában csak a verziózott EXE volt, a `PATH` csak a Windows és a System32 könyvtárakat tartalmazta. A Qt, a böngészőfolyamat és az ONNX Runtime a program saját csomagjából indult. Python DLL nem töltődött be. Kilépéskor az ideiglenes futtatómappa eltűnt.

## Ellenőrzési környezet

A 34 azonos képet használó OCR-mérésben a 6.1-es program 27, a 6.2-es program 31 képet olvasott hibátlanul. Az 1066 karakterből álló összehasonlításban a karakterhibák száma 14-ről 8-ra csökkent. Egyetlen kép eredménye sem romlott. Három képen maradt eltérés az ékezet, a kis- és nagybetűk, illetve a koordináták felismerésében. A modellek letöltését, ellenőrzőösszegét és hálózat nélküli újbóli megnyitását is ellenőriztük.

Az offline önteszt elkülönített profillal, memóriavágólappal, szimulált médiaeszközökkel és helyi HTML-mintákkal futott. A képernyő nélküli Chromium-próba grafikus környezetre vonatkozó GLES-üzenetek mellett is végigfutott. A valódi Windows-ablak külön asztalon, bekapcsolt és kikapcsolt GPU-gyorsítással is betöltötte a kezdőoldalt. A próba az NVIDIA-illesztőprogramot csak olvasta. A profil módosítását szimulált illesztőprogrammal ellenőriztük.

A nyilvános `chatgpt.com` oldalon a dokumentum betöltését, az oldal eredetét, az üzenetmezőt és az automatizálás készenlétét vizsgáltuk. Bejelentkezés, élő üzenetküldés, képfeltöltés és hangbeszélgetés nem történt. A rendszer vágólapja, a kézi képkivágás, a fizikai mikrofon, az aktív játékba történő begépelés és a tartós játékterhelés külön használati próbát igényel.

Az EXE Authenticode-állapota `NotSigned`. A Git-commit és a verziótag GPG-aláírása külön ellenőrzés. A kiadáshoz a program, a `LICENSE.txt` licenc és a `SHA256SUMS.txt` ellenőrzőösszeg-lista tartozik. Személyes böngészőprofil, beállítások, mentett fordítások, futásidejű naplók és OCR-modellek nem kerültek a kiadási fájlok közé.

A [kiadásellenőrzési állomány](evidence/release-v6.2-checks.json) a végleges build adatait tartalmazza. A [Rust változat részletes összehasonlítása](rust-ellenorzes.md) a verziózás előtti fejlesztői méréseket és a funkciók ellenőrzési módját írja le.
