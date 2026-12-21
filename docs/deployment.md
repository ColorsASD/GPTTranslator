# Telepítési útmutató

## Célkörnyezet és korlátok

A GPTTranslator Rust nyelven készült, 64 bites Windows asztali alkalmazás. A Qt 6 felülethez natív C++ kötést használ. A program saját Qt WebEngine ablakban nyitja meg a ChatGPT webes felületét, és helyi JavaScript automatizálást használ.

A fejlesztői parancsok a repository gyökeréből, PowerShellben futnak. A Cargo-csomag neve `gpttranslator`, a kész program neve `GPTTranslator.exe`. A normál Windows-adatmappa `%LOCALAPPDATA%\GPTTranslator`.

Az aktív helyi adatok mind ebből a GPTTranslator könyvtárból működnek:

| Adat | Almappa vagy fájl |
| --- | --- |
| Beállítások és legutóbbi fordítás | `settings.json` |
| Böngésző-munkamenet és webhelyadatok | `browser/storage` |
| Böngésző-gyorsítótár | `browser/cache` |
| Qt-gyorsítótár | `cache` |
| OCR-modellek | `ocr` |
| Eseménynaplók | `logs` |
| NVIDIA-profil állapota | `nvidia-compat` |

Az átnevezéskor ezen a gépen megőrzött helyi mentés a `backups/before-rebrand` almappában található. Ez visszaállítási másolat, az aktív program a fenti közvetlen útvonalakat használja.

## Korábbi adatok átvétele

Az átnevezés előtti adatokhoz megtartott kompatibilitási útvonalak:

| Környezet | Korábbi adatforrás | GPTTranslator adatmappája |
| --- | --- | --- |
| Windows, elérhető `LOCALAPPDATA` | `%LOCALAPPDATA%\Gamer Translator` | `%LOCALAPPDATA%\GPTTranslator` |
| Felhasználói alapkönyvtár | `%USERPROFILE%\.gamer-translator` | `%USERPROFILE%\.gpttranslator` |

A normál indítás az alapértelmezett új profilmappához keres régi adatot. Windows alatt a helyi alkalmazásadat-mappa az elsődleges forrás; ennek hiányában a korábbi felhasználói alapkönyvtár is átvehető. Ha nincs `LOCALAPPDATA`, a program az új `.gpttranslator` mappát használja. Az önteszt és a staging nem veszi át a normál profil adatait.

Az első átvétel a beállításokat, a böngésző tárolóját, az OCR-modelleket és a többi helyi adatot külön átmeneti könyvtárba másolja. A másolat csak a teljes másolás után, egyetlen könyvtárátnevezéssel válik az új profillá. A régi forrásadatok megmaradnak. A már adatot tartalmazó új mappába nincs automatikus egyesítés vagy felülírás.

A program a másolás előtt ellenőrzi a régi példány zárolását, és a régi profil zárát a normál futás végéig megtartja. A korábbi programot az új indítása előtt teljesen zárd be a tálcaikonjánál is. Futó régi példány, nem biztonságosan másolható könyvtár vagy másolási hiba esetén az indítás figyelmeztetés után leáll; az alkalmazás nem folytatja üres profillal. A félbemaradt átmeneti másolat törlődik, a régi adatok megmaradnak.

## Fejlesztőkörnyezet

A kész program használatához elegendő a `GPTTranslator.exe`. A fordításhoz és a forrás ellenőrzéséhez a következő eszközök szükségesek.

| Eszköz | Ellenőrzött környezet |
| --- | --- |
| Rust | `x86_64-pc-windows-msvc`, 1.100.1, Cargo, rustfmt és Clippy |
| Visual Studio 2022 | MSVC v143 x64, C++20, Windows SDK, `cl.exe` és `rc.exe` |
| Qt | 6.11.2 `msvc2022_64`, Widgets, WebEngine, WebChannel, QML, Quick, Positioning és SVG |
| Visual C++ futtatókörnyezet | A 2015–2022-es x64 újraterjeszthető csomag DLL-jei a Windows rendszerkönyvtárában |
| Node.js | A `node --test` parancs a JavaScript-próbákhoz |
| Windows OCR | A teljes motorpróbához angol, az összehasonlításhoz angol és magyar szövegfelismerés |

Az x64-es fejlesztői PowerShellben állítsd be a Qt telepítési útvonalát. A következő útvonal egy példa.

```powershell
$env:QTDIR = 'C:\Qt\6.11.2\msvc2022_64'
rustc --version
cargo --version
Get-Command cl.exe,rc.exe,node.exe
.\tools\prepare-runtime.ps1
.\tools\build-qt.ps1
cargo run --locked --bin GPTTranslator
```

Az elkülönített `build\rust` eszközkészlettel rendelkező munkamappában a `.\tools\enter-dev.ps1` is beállítja a szükséges környezeti változókat az adott PowerShell-folyamatban. A `build.ps1` és a `tools\test.ps1` ezt automatikusan használja, ha nincs megadva `QTDIR`. A helyi fejlesztőkészlet nem része a repositorynak.

A `tools\prepare-runtime.ps1` a `build\runtime` mappába másolja a Qt és a Visual C++ futtatókörnyezetét. A rögzített SHA-256 értékkel ellenőrzött archívumokból az ONNX Runtime 1.29.0 natív DLL-jeit, a wordfreq 3.1.1 magyar, angol, német, francia és spanyol gyakorisági adatait és a licenceket veszi át. A buildhez nem kell Python vagy pip. Az ellenőrzött letöltések a `build\downloads` mappában maradnak. A Rust-csomagok verzióit a `Cargo.lock` rögzíti.

## Forrásellenőrzés

```powershell
.\tools\test.ps1 -Full
```

A parancs a formázás, a Clippy, a Rust-tesztek és a JavaScript-tesztek ellenőrzése után előkészíti a natív környezetet, lefordítja a Qt-kötést, majd külön tesztprofilban lefuttatja az öntesztet. A próba a Qt elkülönített, memóriában működő vágólapját használja. A `-Full` a Chromiumban futó referenciaoldalakat és a szimulált médiaeszközöket is ellenőrzi. Az eredmény a `build\checks\self-test.json` fájlba, az előnézet a `build\checks\preview` mappába kerül.

Az eredeti OCR-mérés megismétléséhez a három ellenőrzött `.onnx` fájl közös könyvtárát kell megadni. A normál alkalmazás első OCR-használatkor tölti le a hiányzó modelleket és ellenőrzi az SHA-256 értéküket. Az offline önteszt csak a megadott modelleket olvassa. A helyi példában a modellek külön másolata a `build\rust\models` mappában van.

```powershell
.\tools\test.ps1 -Offline -Full -ModelDirectory build\rust\models -Benchmark
```

A `-Benchmark` a 19 eredeti kép eredményét a `build\checks\rustocr.json` fájlba, a további 15 képét a `build\checks\rustocr-additional.json` fájlba írja. Ha bármelyik mintán több a karakterhiba a 6.1-es eredménynél, az ellenőrzés hibával áll le. A `-Offline` a Cargo csomagjait és a natív függőségeket is helyi gyorsítótárból várja.

## Tesztprogram készítése

```powershell
.\build.ps1 -OutputDirectory dist\rust -Full -SelfTestSeconds 120 -ModelDirectory build\rust\models -PreviewDirectory dist\rust\preview
```

A `-SkipDependencyInstall` a már előkészített gyorsítótárat használja. A `-ModelDirectory` elhagyásakor a modellfüggő motorpróbák kimaradnak. A normál kimenet a `dist\GPTTranslator.exe`, a fenti példában a `dist\rust\GPTTranslator.exe` készül el. Az indító a Qt-t, a natív OCR-függőségeket, a szótárakat és a licencfájlokat a saját Windows-erőforrásából bontja ki. A programfolyamat minden fájlt ellenőriz, és kilépéskor az indító eltávolítja az ideiglenes mappát.

A build külön átmeneti mappában ellenőrzi az EXE-t. A két jelentés és a korábbi program csak sikeres ellenőrzés után cserélődik. Ha a korábbi EXE zárolt, a hozzá tartozó jelentések is visszaállnak.

## A kész EXE offline próbája

A csomagjegyzék, a forrásfájlok, a Windows-verzióadatok, az ikon és az EXE közös ellenőrzése a projekt gyökeréből futtatható.

```powershell
.\tools\verify-build.ps1 -Exe .\dist\rust\GPTTranslator.exe -Full -Seconds 120 -ModelDirectory build\rust\models
```

A parancs az EXE melletti `build-manifest.json` fájlt használja, és siker esetén frissíti a `self-test.json` jelentést. A próba idejére csak a Windows és a rendszerkönyvtár szerepel a `PATH` változóban. A program közvetlenül, a forráskód nélkül is tesztelhető. Grafikus programnál a `Start-Process` megvárja a kilépést.

```powershell
$p = Start-Process .\dist\rust\GPTTranslator.exe -ArgumentList '--self-test-report', 'offline.json', '--self-test-duration', '120', '--self-test-full' -PassThru -Wait -WindowStyle Hidden
$p.ExitCode
Get-Content -Raw -Encoding UTF8 .\offline.json | ConvertFrom-Json
```

A sikeres futás kilépési kódja `0`, a jelentésben a `passed` értéke `true`. A `--self-test-model-dir` megadásával külön ellenőrizhető a tényleges RapidOCR és Windows OCR, a `--self-test-preview` kapcsolóval pedig az előnézetek mappája adható meg.

## Elkülönített élő felületi próba

```powershell
& '.\dist\rust\GPTTranslator.exe' --staging
```

A staging az élő ChatGPT-t külön ideiglenes profillal nyitja meg. A figyelés kezdetben ki van kapcsolva, és a rendszerintegrációk tesztmódban nem működnek. A kézzel elküldött szöveg az élő szolgáltatáshoz kerül. A `--staging --staging-report staging.json` indítás csak a nyilvános kezdőoldal betöltését, az eredetet, az üzenetmezőt és az automatizálás készenlétét ellenőrzi. Az eredmény mentése után a program kilép.

A hálózati és gépfüggő próbák külön kapcsolóval indíthatók.

```powershell
.\tools\test.ps1 -Full -ModelDirectory build\rust\models -Benchmark -DownloadTest -Staging -RestartTest -DriverProbe -PackagedExe dist\rust\GPTTranslator.exe
```

- A `-DownloadTest` üres ideiglenes mappába tölti le, ellenőrzi és hálózat nélkül újra megnyitja a három OCR-modellt.
- A `-Staging` a kezdőoldal betöltését és külön Windows-asztalon a natív ablakot vizsgálja. A kétpéldányos próba saját Windows-környezeti változókat és mintaadatokat használ. A `-PackagedExe` külön ellenőrzi a becsomagolt program ablakát.
- A `-RestartTest` a fejlesztői program saját, 1680 × 900 képpontos tesztablakában módosítja a GPU-gyorsítást, és ellenőrzi a lap betöltését, a mentést, az új folyamatot és a profilzárakat. A `-PackagedExe` megadásával a kész EXE-re is megismétli a próbát. Az újraindítás ellenőrzése ezt az ablakméretet igényli.
- A `-DriverProbe` NVIDIA-illesztőprogramot igényel. Két külön, csak olvasó NVAPI-munkamenet eredményét hasonlítja össze.

A [Rust változat ellenőrzési jelentése](rust-ellenorzes.md) külön jelzi a helyi és az élő próbák határait. A [v6.2 kiadási jelentése](release-v6.2.md) a verziózott EXE ellenőrzését tartalmazza.

## Kiadás és visszaállítás

A kész EXE-t csak a forrás-, csomag- és offline ellenőrzés után cseréld a használt példányra. Zárt alkalmazás mellett készíts helyi biztonsági másolatot a `%LOCALAPPDATA%\GPTTranslator` könyvtárról. Ez bejelentkezési munkamenetet és fordításszöveget is tartalmazhat, ezért ne kerüljön repositoryba.

A kiadáshoz tartozó fájlméretet, SHA-256 értéket és teszteredményt mindig a tényleges új buildből rögzítsd. A [korábbi kiadásellenőrzések](history/README.md) az archívumban megnevezett korábbi EXE-kre érvényesek.

Az Authenticode-aláíráshoz a `tools\sign_release.ps1` a tanúsítvány ujjlenyomatát, a pontos kiadót, az elfogadott bemeneti SHA-256 értéket, a SignTool helyét és a hiteles időbélyegző URL-jét kéri. Alapértelmezett bemenete `dist\staging\verified\GPTTranslator.exe`, kimenete `dist\release-signed\GPTTranslator.exe`. A Git-commit vagy tag GPG-aláírása önmagában nem írja alá a Windows EXE-t.

Hiba esetén zárd be az új programot, és állítsd vissza a korábbi EXE-t. A böngészőprofil visszafelé kompatibilitása nem garantált; szükség esetén a zárt programhoz készített teljes adatmappa-másolatot használd.
