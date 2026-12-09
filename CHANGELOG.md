# Changelog

<!-- Format: one section per version `## X.Y.Z – YYYY-MM-DD` with `### English` and `### Deutsch`, groups `**New**`/`**Improved**`/`**Fixed**` (`**Neu**`/`**Verbessert**`/`**Behoben**`), entries `- **Title.** Sentence.` or `- Sentence.`
     Add changes users notice under `## Unreleased`; a release renames it to `## X.Y.Z – date`. Cutline and the GitHub release notes read exactly this layout. -->

## Unreleased

### English

**New**

**Improved**

**Fixed**

### Deutsch

**Neu**

**Verbessert**

**Behoben**

## 0.28.2 – 2026-12-09

### English

**Fixed**
- **HEVC export with AMD graphics.** Exporting H.265/HEVC with the AMD hardware encoder no longer fails right at the start. The colour information is still written correctly.

### Deutsch

**Behoben**
- **HEVC-Export mit AMD-Grafik.** Der Export in H.265/HEVC mit dem AMD-Hardware-Encoder bricht nicht mehr gleich am Anfang ab. Die Farbangaben werden weiterhin richtig geschrieben.

## 0.28.1 – 2026-12-06

### English

**Fixed**
- **Trimming very short clips.** Dragging the edge of a clip shorter than 0.05 seconds at the end or start of its video no longer crashes Cutline. Rolling the cut between two tiny clips no longer crashes either.

### Deutsch

**Behoben**
- **Sehr kurze Clips trimmen.** Das Ziehen am Rand eines Clips unter 0,05 Sekunden am Ende oder Anfang seines Videos lässt Cutline nicht mehr abstürzen. Das gilt auch für das Verschieben des Schnitts zwischen zwei winzigen Clips.

## 0.28.0 – 2026-12-06

### English

**New**
- **Update window at start.** When a new version is found at start, the update window opens once by itself. "Don't show again" turns this off, and Settings → Updates turns it back on.
- **Voice-over with the play key.** While the voice-over window is open, the play key starts and stops the recording or cancels the countdown.

**Improved**
- **Pause at once.** The play key now pauses the moment you press it. Hold it to keep playing at double speed.
- **Faster end of large exports.** MP4 and MOV files above about 4 GB are no longer copied a second time after encoding, and the export shows "Finishing file …" instead of a full bar that stands still.
- **Error reports of one installation belong together.** A report now carries a random number made on your computer the first time one is sent, so the developer can see that several reports come from the same installation. It is no name and is derived from nothing on your computer; reports stay optional.

### Deutsch

**Neu**
- **Update-Fenster beim Start.** Findet Cutline beim Start eine neue Version, öffnet sich das Update-Fenster einmal von selbst. „Nicht mehr anzeigen“ schaltet das ab, unter Einstellungen → Updates lässt es sich wieder einschalten.
- **Sprachaufnahme mit der Abspieltaste.** Ist das Sprachaufnahme-Fenster offen, startet und beendet die Abspieltaste die Aufnahme oder bricht den Countdown ab.

**Verbessert**
- **Sofort pausieren.** Die Abspieltaste pausiert jetzt schon beim Drücken. Gedrückt halten spielt weiter mit doppelter Geschwindigkeit.
- **Schnelleres Ende großer Exporte.** MP4- und MOV-Dateien über etwa 4 GB werden nach dem Kodieren nicht mehr ein zweites Mal kopiert, und der Export zeigt „Datei wird fertiggestellt …“ statt eines vollen Balkens, der stillsteht.
- **Fehlerberichte einer Installation gehören zusammen.** Ein Bericht trägt jetzt eine Zufallsnummer, die beim ersten Senden auf deinem Computer entsteht. So sieht der Entwickler, dass mehrere Berichte von derselben Installation kommen. Sie ist kein Name und wird aus nichts auf deinem Computer abgeleitet; Berichte bleiben freiwillig.

## 0.27.1 – 2026-12-02

### English

**Fixed**
- **Nudging with Alt+arrow keys.** Clips stay exactly on the frames, so repeated nudges no longer leave a black frame at a cut or move a clip to a new track.
- **Pasted and duplicated groups.** Copies of grouped clips form a group of their own, so clicking, moving or ungrouping a copy no longer affects the originals.
- **Rolling next to a reversed clip.** Moving the cut with Alt+drag keeps the picture of a reversed clip and only adds or removes frames at the cut.
- **Locked tracks in the selection.** Delete, V, speed, flip, the volume and fade handles and Alt+arrow keys now change the clips on unlocked tracks and leave the locked ones alone, instead of doing nothing.
- **Esc while dragging.** Esc now also cancels a roll, a slip and a fade or volume drag.
- **Importing subtitles.** An imported SRT or VTT file becomes a real caption track that the Captions panel, "Style for all", "Split again" and "Translate captions" work on, and one undo removes it. Overlapping cues no longer create one new track each: a cue ends where the next one starts. Tags like italics or colors, missing blank lines between cues and UTF-16 files are handled, and cues without length are skipped and counted in the message.
- **"Split again".** On a locked caption track it now refuses instead of adding a second set of captions, one undo brings the old captions back, and a hidden caption track stays hidden.
- **Subtitle files and disabled captions.** Captions switched off with V are no longer written to SRT or VTT files.
- **Typing times.** Start, Duration and Source from accept the format they show (0:04.19 is 4 seconds and 19 frames), timecodes, a decimal comma, frames like 12f and steps like +12f.
- **Keyframes.** A keyframe set after pausing lands on the frame shown, not between two frames. With the playhead outside the clip, keyframed values and the keyframe button are grayed out instead of writing an invisible key at the clip's end or over its first key.
- **Sliders while the selection changes.** A slider drag stays with the clip it started on when another clip gets selected mid-drag, for example by a finished download or Ctrl+A.
- **Settings with two windows.** A second Cutline window no longer undoes settings and recent projects changed in the first one.
- **Damaged settings.** One wrong value in the settings file now only resets that value, a file that is briefly locked is no longer replaced by the defaults, and a broken file is kept as a copy.
- **Long exports in sections.** Trails and motion blur no longer restart at a section border, videos with a variable frame rate (phone footage) no longer jump by a frame there, and long still images and sped-up clips are no longer rendered again from their start in every section, so such exports finish faster. Clips with reverb are counted until their echo ends when the sections are planned.
- **Small fixes.** Esc in the project name field keeps the old name, and hand-edited values for the quick actions are kept within their sliders' ranges.

### Deutsch

**Behoben**
- **Verschieben mit Alt+Pfeiltasten.** Clips bleiben genau auf den Bildern, wiederholtes Verschieben hinterlässt kein schwarzes Bild mehr an einem Schnitt und schiebt keinen Clip mehr auf eine neue Spur.
- **Eingefügte und duplizierte Gruppen.** Kopien gruppierter Clips bilden eine eigene Gruppe, ein Klick, Verschieben oder Aufheben der Gruppe bei einer Kopie betrifft die Originale nicht mehr.
- **Rollen neben einem rückwärts laufenden Clip.** Das Verschieben des Schnitts mit Alt+Ziehen behält das Bild eines rückwärts laufenden Clips und fügt nur am Schnitt Bilder hinzu oder nimmt sie weg.
- **Gesperrte Spuren in der Auswahl.** Löschen, V, Geschwindigkeit, Spiegeln, die Lautstärke- und Blendengriffe und Alt+Pfeiltasten ändern jetzt die Clips auf nicht gesperrten Spuren und lassen die gesperrten unberührt, statt nichts zu tun.
- **Esc beim Ziehen.** Esc bricht jetzt auch Rollen, Slip und das Ziehen von Blende oder Lautstärke ab.
- **Untertitel importieren.** Eine importierte SRT- oder VTT-Datei wird eine echte Untertitelspur, mit der Untertitel-Liste, „Stil auf alle“, „Neu aufteilen“ und „Untertitel übersetzen“ arbeiten, und ein Rückgängig entfernt sie. Überlappende Einträge legen nicht mehr je eine neue Spur an: ein Eintrag endet, wo der nächste beginnt. Formatierungen wie Kursiv oder Farben, fehlende Leerzeilen zwischen Einträgen und UTF-16-Dateien werden verarbeitet, Einträge ohne Länge übersprungen und in der Meldung gezählt.
- **„Neu aufteilen“.** Auf einer gesperrten Untertitelspur lehnt es jetzt ab, statt einen zweiten Satz Untertitel anzulegen, ein Rückgängig bringt die alten Untertitel zurück, und eine ausgeblendete Untertitelspur bleibt ausgeblendet.
- **Untertiteldateien und ausgeschaltete Untertitel.** Mit V ausgeschaltete Untertitel werden nicht mehr in SRT- oder VTT-Dateien geschrieben.
- **Zeiten eintippen.** Start, Dauer und Quelle ab nehmen das Format an, das sie zeigen (0:04,19 sind 4 Sekunden und 19 Bilder), dazu Timecodes, Dezimalkomma, Bilder wie 12f und Schritte wie +12f.
- **Keyframes.** Ein Keyframe nach dem Anhalten liegt auf dem gezeigten Bild statt zwischen zwei Bildern. Steht der Abspielkopf außerhalb des Clips, sind Werte mit Keyframes und die Keyframe-Raute ausgegraut, statt einen unsichtbaren Keyframe am Clipende oder über den ersten zu schreiben.
- **Regler bei wechselnder Auswahl.** Ein gezogener Regler bleibt beim Clip, auf dem er begann, wenn mitten im Ziehen ein anderer Clip ausgewählt wird, etwa durch einen fertigen Download oder Strg+A.
- **Einstellungen mit zwei Fenstern.** Ein zweites Cutline-Fenster macht im ersten geänderte Einstellungen und zuletzt geöffnete Projekte nicht mehr rückgängig.
- **Beschädigte Einstellungen.** Ein falscher Wert in der Einstellungsdatei setzt nur noch diesen Wert zurück, eine kurz gesperrte Datei wird nicht mehr durch die Standardwerte ersetzt, und eine kaputte Datei bleibt als Kopie erhalten.
- **Lange Exporte in Abschnitten.** Nachzieher und Bewegungsunschärfe beginnen an einer Abschnittsgrenze nicht mehr von vorn, Videos mit variabler Bildrate (Handyvideos) springen dort nicht mehr um ein Bild, und lange Standbilder und beschleunigte Clips werden nicht mehr in jedem Abschnitt von ihrem Anfang an berechnet, solche Exporte sind dadurch schneller fertig. Clips mit Hall zählen bei der Planung der Abschnitte, bis ihr Nachhall endet.
- **Kleine Korrekturen.** Esc im Feld für den Projektnamen behält den alten Namen, und von Hand geänderte Werte der Schnellaktionen bleiben in den Bereichen ihrer Regler.

## 0.27.0 – 2026-12-02

### English

**New**
- **Compound clips.** Select clips, even on several tracks, and choose "Create compound clip" in the right-click menu (Alt+G): they become one clip you can move, trim, speed up, fade, blend and give effects like any video. Its content is rendered in the background (a line on the clip shows the progress), the export waits for it. Double-click a compound clip to open it and edit its content like a timeline of its own; the bar above the timeline shows where you are and takes you back out, and the clip renders again with your changes. "Dissolve compound clip" puts the clips back. Projects with compound clips need this version or newer.

**Fixed**
- **Preview after replacing a file.** After "Replace clip" or "Relink media" the stopped preview could keep showing the old file's picture.

### Deutsch

**Neu**
- **Verbund-Clips.** Clips auswählen, auch auf mehreren Spuren, und im Rechtsklick-Menü „Verbund-Clip erstellen“ wählen (Alt+G): Sie werden zu einem Clip, den du wie jedes Video verschieben, kürzen, beschleunigen, überblenden, mischen und mit Effekten versehen kannst. Sein Inhalt wird im Hintergrund berechnet (eine Linie am Clip zeigt den Fortschritt), der Export wartet darauf. Ein Doppelklick öffnet einen Verbund-Clip, sein Inhalt lässt sich dann wie eine eigene Zeitleiste bearbeiten; die Leiste über der Zeitleiste zeigt, wo du bist, und führt wieder hinaus, danach wird der Clip mit deinen Änderungen neu berechnet. „Verbund-Clip auflösen“ legt die Clips zurück. Projekte mit Verbund-Clips brauchen diese Version oder neuer.

**Behoben**
- **Vorschau nach dem Ersetzen einer Datei.** Nach „Clip ersetzen“ oder „Medien neu verknüpfen“ konnte die angehaltene Vorschau weiter das Bild der alten Datei zeigen.

## 0.26.0 – 2026-12-02

### English

**New**
- **Several aspect ratios in one go.** In the export window you can tick more than one aspect ratio, for example the project's 16:9 and 9:16; one click queues one video per shape, named "Name 9x16.mp4" and so on, with parts in a folder per shape.
- **Three more blend modes.** Overlay, Soft light and Difference join the blend modes of a clip; they look the same in the player and in the export. Projects using them need this version or newer.
- **Auto color.** The Auto button in Adjust sets white balance, brightness and contrast of the selected clips from their own picture, using only the usual sliders and within moderate limits, so a night scene stays dark and a sunset warm. One undo step takes it back.
- **Scopes.** A button in the player bar shows a luma histogram and an RGB parade of the picture in a corner of the player; it measures the topmost video or image under the playhead.
- **Translate captions.** Captions can be translated between German and English on this computer, nothing goes online: "Translate captions …" in the captions list puts the translation on a new, hidden track with the same timing and leaves the original untouched; the track's eye switches the language, one undo step takes it back. The translation model (about 215 MB) is downloaded once under Settings → Models.

**Improved**
- **Changing the playback speed keeps the sound.** Picking another speed in the player or holding Space for 2× no longer makes the sound drop out for a moment: the sound plays on and blends into the new speed, picture and sound stay together.

### Deutsch

**Neu**
- **Mehrere Seitenverhältnisse auf einmal.** Im Export-Fenster lassen sich mehrere Seitenverhältnisse ankreuzen, zum Beispiel das 16:9 des Projekts und 9:16; ein Klick reiht pro Format ein Video ein, benannt „Name 9x16.mp4“ usw., Teile landen in einem eigenen Ordner pro Format.
- **Drei weitere Mischmodi.** Überlagern, Weiches Licht und Differenz ergänzen die Mischmodi eines Clips; im Player sehen sie aus wie im Export. Projekte damit brauchen diese oder eine neuere Version.
- **Auto-Farbe.** Der Knopf Auto unter Anpassen stellt Weißabgleich, Helligkeit und Kontrast der ausgewählten Clips nach ihrem eigenen Bild ein, nur über die gewohnten Regler und in maßvollen Grenzen, damit eine Nachtszene dunkel und ein Sonnenuntergang warm bleibt. Ein Rückgängig-Schritt nimmt es zurück.
- **Messanzeigen.** Ein Knopf in der Player-Leiste zeigt ein Helligkeits-Histogramm und eine RGB-Parade des Bildes in einer Ecke des Players; gemessen wird das oberste Video oder Bild unter dem Abspielkopf.
- **Untertitel übersetzen.** Untertitel lassen sich auf diesem Computer zwischen Deutsch und Englisch übersetzen, nichts geht ins Internet: „Untertitel übersetzen …“ in der Untertitel-Liste legt die Übersetzung mit denselben Zeiten auf eine neue, ausgeblendete Spur und lässt das Original unverändert; das Auge der Spur wechselt die Sprache, ein Rückgängig-Schritt nimmt es zurück. Das Übersetzungsmodell (etwa 215 MB) wird einmal unter Einstellungen → Modelle geladen.

**Verbessert**
- **Tempowechsel ohne Tonaussetzer.** Eine andere Wiedergabegeschwindigkeit im Player oder Leertaste halten für 2× lässt den Ton nicht mehr kurz verstummen: Der Ton spielt weiter und blendet in das neue Tempo über, Bild und Ton bleiben zusammen.

## 0.25.1 – 2026-12-01

### English

**Fixed**
- **Exact colors in the export.** Exported videos came out about three levels darker and browner than the original and the player; now the colors match, and putting the picture together is a bit faster.
- **HDR phone videos keep their look.** HDR videos (HLG and PQ, as iPhones and many Android phones record by default) looked dim and pale in the player, the proxies and the export; they are now converted to normal video colors. Proxies of such videos are built once more.
- **Final Cut Pro projects with camera footage.** Clips from files with timecode (most cameras and iPhones) played the wrong part of the file or stayed black after an FCPXML import; they now show the right part. A clip inside a compound clip no longer turns up a second time on its own track, and synchronized and multicam clips are named in the import report.
- **Back to default on several clips.** With several clips selected, setting reverb to 0, channels to Auto or turning karaoke off changed only the shown clip; now it reaches all selected clips, and values you did not touch stay as they are.
- **Paste into another project.** Clips copied in one project and pasted into another failed with "media not found" and left the clip under the playhead split; now their media come along, and a paste that fails changes nothing.
- **Broken import files.** Damaged FCPXML files (size 0, absurd frame rates or times, extremely deep nesting) give a valid project or a clear error instead of a broken project or a crash.
- **Safer stock downloads.** Freesound and Pexels files get a clean file name and stop at 2 GB, and the API keys file is readable only by you on macOS and Linux.

### Deutsch

**Behoben**
- **Genaue Farben im Export.** Exportierte Videos waren etwa drei Stufen dunkler und bräunlicher als das Original und der Player; jetzt stimmen die Farben, und das Zusammensetzen des Bildes ist etwas schneller.
- **HDR-Handyvideos behalten ihren Look.** HDR-Videos (HLG und PQ, wie iPhones und viele Android-Handys sie standardmäßig aufnehmen) wirkten im Player, in den Proxys und im Export matt und blass; sie werden jetzt in normale Videofarben umgerechnet. Proxys solcher Videos werden einmal neu erstellt.
- **Final-Cut-Pro-Projekte mit Kameraaufnahmen.** Clips aus Dateien mit Timecode (die meisten Kameras und iPhones) zeigten nach einem FCPXML-Import die falsche Stelle der Datei oder blieben schwarz; jetzt zeigen sie die richtige Stelle. Ein Clip in einem zusammengesetzten Clip erscheint nicht mehr ein zweites Mal auf einer eigenen Spur, und synchronisierte und Multicam-Clips stehen im Import-Bericht.
- **Zurück auf Standard bei mehreren Clips.** Bei mehreren ausgewählten Clips änderten Hall auf 0, Kanäle auf Automatisch oder Karaoke aus nur den angezeigten Clip; jetzt gilt es für alle ausgewählten Clips, und Werte, die du nicht angefasst hast, bleiben, wie sie sind.
- **Einfügen in ein anderes Projekt.** In einem Projekt kopierte Clips scheiterten beim Einfügen in ein anderes mit „Medium nicht gefunden“ und ließen den Clip unter dem Abspielkopf geteilt zurück; jetzt kommen ihre Medien mit, und ein Einfügen, das scheitert, ändert nichts.
- **Kaputte Importdateien.** Beschädigte FCPXML-Dateien (Größe 0, unsinnige Bildraten oder Zeiten, extrem tiefe Verschachtelung) ergeben ein gültiges Projekt oder eine klare Fehlermeldung statt eines kaputten Projekts oder eines Absturzes.
- **Sicherere Stock-Downloads.** Freesound- und Pexels-Dateien bekommen einen sauberen Dateinamen und stoppen bei 2 GB, und die Datei mit den API-Schlüsseln ist unter macOS und Linux nur für dich lesbar.

## 0.25.0 – 2026-12-01

### English

**New**
- **Blend modes.** Video, images, stickers and text can mix with the layers below them: choose Multiply, Screen, Add, Darken or Lighten under Blend mode next to Opacity; the player shows it as the export does.
- **Volume per track.** Every video and audio track has its own volume (−60 to +12 dB) on top of the clip volume, in playback and in the export: hover the speaker in the track head and drag the slider, double-click sets 0 dB. Versions up to 0.24.0 cannot open a project saved by this version.

**Improved**
- **Color picker is one undo step.** Everything you change between opening a color picker and closing it is undone with a single Ctrl+Z.
- **Preview speed is remembered.** The playback speed chosen in the player stays after a restart.

**Fixed**
- **Sound starts at once deep in long clips with audio effects.** Playing far into a long recording with noise reduction, compressor, EQ, reverb or a filter no longer decodes the clip from its start: the sound comes right away instead of seconds later, after the picture had already started without it.
- **Replacing a clip leaves the others in place.** A shorter file shortens only the replaced clip and leaves a gap, also on the main track with the magnet on.
- **No false crash report.** After a shutdown, a power loss or when Cutline was ended from outside, the next start no longer offers to send a crash report; the short notice with Export log stays.
- **4K playback no longer waits on a silent graphics card.** If the hardware decoder delivers no picture within 4 seconds, the player switches to software decoding for that file instead of staying black.
- **Mac: file names stay as they are in messages.** Messages naming a file or project, such as “Alt+J Remix.cutline”, no longer turn Ctrl+ and Alt+ in that name into Cmd+ and Option+.

### Deutsch

**Neu**
- **Mischmodi.** Videos, Bilder, Sticker und Text können sich mit den Ebenen darunter mischen: unter Mischmodus neben der Deckkraft Multiplizieren, Negativ multiplizieren, Addieren, Abdunkeln oder Aufhellen wählen; der Player zeigt es wie der Export.
- **Lautstärke pro Spur.** Jede Video- und Audiospur hat eine eigene Lautstärke (−60 bis +12 dB), die zur Clip-Lautstärke dazukommt, bei der Wiedergabe und im Export: mit der Maus auf den Lautsprecher im Spurkopf gehen und den Regler ziehen, Doppelklick setzt 0 dB. Versionen bis 0.24.0 können ein mit dieser Version gespeichertes Projekt nicht öffnen.

**Verbessert**
- **Farbwähler ist ein Rückgängig-Schritt.** Alles, was du zwischen Öffnen und Schließen eines Farbwählers änderst, nimmt ein einziges Strg+Z zurück.
- **Vorschau-Tempo bleibt gespeichert.** Das im Player gewählte Wiedergabetempo bleibt nach einem Neustart erhalten.

**Behoben**
- **Ton startet sofort tief in langen Clips mit Audioeffekten.** Wiedergabe weit hinten in einer langen Aufnahme mit Rauschunterdrückung, Kompressor, Equalizer, Hall oder Filter dekodiert den Clip nicht mehr von seinem Anfang: Der Ton kommt sofort statt Sekunden später, wenn das Bild schon ohne ihn lief.
- **Clip ersetzen lässt die anderen stehen.** Eine kürzere Datei kürzt nur den ersetzten Clip und lässt eine Lücke, auch auf der Hauptspur mit Magnet.
- **Kein falscher Absturzbericht.** Nach dem Herunterfahren, einem Stromausfall oder wenn Cutline von außen beendet wurde, bietet der nächste Start keinen Absturzbericht mehr an; der kurze Hinweis mit Protokoll exportieren bleibt.
- **4K-Wiedergabe wartet nicht mehr auf eine stumme Grafikkarte.** Liefert der Hardware-Decoder nach 4 Sekunden kein Bild, wechselt der Player für diese Datei auf Software-Decodierung, statt schwarz zu bleiben.
- **Mac: Dateinamen bleiben in Meldungen unverändert.** Meldungen mit einem Datei- oder Projektnamen wie „Alt+J Remix.cutline“ machen aus Strg+ und Alt+ in diesem Namen nicht mehr Cmd+ und Option+.

## 0.24.0 – 2026-11-30

### English

**New**
- **macOS preview.** Cutline now comes for Macs with Apple Silicon (macOS 11 or newer) as Cutline.app, FFmpeg included. It is a preview that has not been tested on a real Mac yet. The app is not signed: on the first start, open System Settings → Privacy & Security and click "Open Anyway".

### Deutsch

**Neu**
- **macOS-Vorschau.** Cutline gibt es jetzt für Macs mit Apple Silicon (macOS 11 oder neuer) als Cutline.app, FFmpeg inklusive. Es ist eine Vorschau, die noch nicht auf einem echten Mac getestet wurde. Die App ist nicht signiert: Beim ersten Start in den Systemeinstellungen unter Datenschutz & Sicherheit auf „Dennoch öffnen“ klicken.

## 0.23.0 – 2026-11-29

### English

**New**
- **Replace a clip.** Drop media on a clip while holding Alt, or choose "Replace clip …" in its context menu, to swap its source while position, effects, look, keyframes, fades and transitions stay; a shorter file shortens the clip.

### Deutsch

**Neu**
- **Clip ersetzen.** Medien mit gedrückter Alt-Taste auf einen Clip ziehen oder im Kontextmenü „Clip ersetzen …“ wählen tauscht seine Quelle aus; Position, Effekte, Aussehen, Keyframes, Blenden und Übergänge bleiben, eine kürzere Datei kürzt den Clip.

## 0.22.1 – 2026-11-29

### English

**Fixed**
- **Keyframe selection after trimming.** When trimming or undoing shifts the keyframes of a clip, the selected keyframe is deselected, so Delete no longer removes a different keyframe.
- **Picture sooner when playback starts.** While a proxy is still being built, the build waits until the picture is there, and frames still being prepared for the stopped player no longer hold up the start; the sound also no longer starts without a picture on a busy computer.
- **No 7-second freeze at the end of proxy parts.** When playback switches from finished proxy parts to the original video and the original is slow to start, the picture continues about a second sooner.
- **Rescued project states are kept.** When a project could not be saved, the copy kept in its backup folder is no longer removed after 30 automatic backups; two restores in quick succession also no longer overwrite the backup of the state before them.
- **Projects open in another window stay in place.** Renaming, deleting and moving the projects folder leave a project that another Cutline window has open alone and say so, instead of creating a second copy; renaming an older project keeps the file as it was beside it, like opening does.
- **No leftovers after a failed archive.** When archiving fails, for example because the drive is full, the half-copied archive folder is removed.
- **Error reports hide more of your folder names.** Folder names with brackets or an apostrophe, like "Videos (2024)" or "Anna's Wedding", are now hidden completely in reports and exported logs.
- **Archives only take fonts, LUTs and masks along.** Archiving copies only font, LUT and mask files a project uses, never other files a project names in their place.
- **Old program files after an update.** Files of the previous version that were still in use during cleanup are removed at a later start.
- **Sound in sync for videos whose audio starts late.** In videos whose sound starts a moment after the picture, as in some camera and screen recordings, the sound is no longer moved forward at the start of a clip, so preview and export play it in sync with the picture, and playback no longer repeats a piece of it after a few seconds.
- **Split again keeps word colors.** Splitting captions again keeps the colors of colored words.
- **Colored letters in ligatures.** When a color change falls between letters a font joins into one sign, such as "fi", the export no longer draws one letter over the other.

### Deutsch

**Behoben**
- **Keyframe-Auswahl nach dem Kürzen.** Verschiebt Kürzen oder Rückgängig die Keyframes eines Clips, wird der ausgewählte Keyframe abgewählt, damit Entf keinen anderen Keyframe mehr löscht.
- **Schneller ein Bild beim Abspielen.** Wird noch ein Proxy erstellt, wartet die Erstellung, bis das Bild da ist, und Bilder, die noch für den angehaltenen Player vorbereitet werden, halten den Start nicht mehr auf; auf einem ausgelasteten Rechner startet der Ton auch nicht mehr ohne Bild.
- **Kein 7-Sekunden-Standbild am Ende von Proxy-Teilen.** Wechselt die Wiedergabe von fertigen Proxy-Teilen zum Originalvideo und startet das Original langsam, läuft das Bild etwa eine Sekunde früher weiter.
- **Gerettete Projektstände bleiben erhalten.** Konnte ein Projekt nicht gespeichert werden, wird die im Sicherungsordner abgelegte Kopie nicht mehr nach 30 automatischen Sicherungen entfernt; zwei schnell hintereinander wiederhergestellte Sicherungen überschreiben auch nicht mehr die Sicherung des Stands davor.
- **In einem anderen Fenster geöffnete Projekte bleiben, wo sie sind.** Umbenennen, Löschen und das Verschieben des Projektordners lassen ein Projekt, das ein anderes Cutline-Fenster geöffnet hat, in Ruhe und melden das, statt eine zweite Kopie zu erzeugen; beim Umbenennen eines älteren Projekts bleibt die Datei wie beim Öffnen im alten Zustand daneben erhalten.
- **Keine Reste nach fehlgeschlagenem Archivieren.** Schlägt das Archivieren fehl, etwa weil das Laufwerk voll ist, wird der halb kopierte Archivordner entfernt.
- **Fehlerberichte verbergen mehr von deinen Ordnernamen.** Ordnernamen mit Klammern oder Apostroph wie „Videos (2024)“ oder „Anna's Hochzeit“ werden in Berichten und exportierten Protokollen jetzt vollständig verborgen.
- **Archive nehmen nur Schriften, LUTs und Masken mit.** Das Archivieren kopiert nur Schrift-, LUT- und Maskendateien, die ein Projekt verwendet, nie andere Dateien, die ein Projekt an ihrer Stelle nennt.
- **Alte Programmdateien nach einem Update.** Dateien der vorherigen Version, die beim Aufräumen noch in Benutzung waren, werden bei einem späteren Start entfernt.
- **Ton synchron bei Videos mit spät beginnendem Ton.** Bei Videos, deren Ton etwas nach dem Bild beginnt, wie bei manchen Kamera- und Bildschirmaufnahmen, wird der Ton am Anfang eines Clips nicht mehr nach vorn gezogen: Vorschau und Export spielen ihn synchron zum Bild, und die Wiedergabe wiederholt nach einigen Sekunden kein Stück mehr.
- **Neu aufteilen behält Wortfarben.** Werden Untertitel neu aufgeteilt, behalten farbige Wörter ihre Farbe.
- **Farbige Buchstaben in Ligaturen.** Fällt ein Farbwechsel zwischen Buchstaben, die eine Schrift zu einem Zeichen verbindet, etwa „fi“, zeichnet der Export nicht mehr einen Buchstaben über den anderen.

## 0.22.0 – 2026-11-28

### English

**New**
- **Color single words.** Mark a word or any part of a text in the inspector and pick a color: only the marked part changes, in the player and in the export. An eraser next to the color removes the word colors.

**Improved**
- **Keyframes in the timeline.** The keyframe diamonds on the selected clip are larger and can be clicked to select a keyframe, removed with Delete or Backspace, and dragged to another time.

**Fixed**
- **JPEG and TGA images show again.** Such an image stayed black in the player and had no picture on its clip, in the media list and on the project tile; the export was not affected.
- **Playback deep in a long clip starts at once.** The sound was read from the start of the clip every time: far into a long recording the player loaded for seconds and then played for a moment without sound.

### Deutsch

**Neu**
- **Einzelne Wörter einfärben.** Im Inspektor ein Wort oder einen beliebigen Teil des Textes markieren und eine Farbe wählen: nur der markierte Teil ändert sich, im Player und im Export. Ein Radierer neben der Farbe entfernt die Wortfarben.

**Verbessert**
- **Keyframes in der Zeitleiste.** Die Keyframe-Rauten am ausgewählten Clip sind größer, lassen sich anklicken und so auswählen, mit Entf oder Rücktaste löschen und auf eine andere Zeit ziehen.

**Behoben**
- **JPEG- und TGA-Bilder werden wieder angezeigt.** Ein solches Bild blieb im Player schwarz und hatte kein Bild auf dem Clip, in der Medienliste und auf der Projektkachel; der Export war nicht betroffen.
- **Wiedergabe tief in einem langen Clip startet sofort.** Der Ton wurde jedes Mal vom Clip-Anfang an gelesen: weit hinten in einer langen Aufnahme lud der Player sekundenlang und spielte dann kurz ohne Ton.

## 0.21.0 – 2026-11-28

### English

**New**
- **Playback speed in the player.** A small menu in the player bar plays the preview at 0.25× to 2×, with sound at its normal pitch. Project and export stay as they are.
- **Hold the play key for 2×.** Holding Space during playback plays at double speed until you let go; a short press still pauses.

**Improved**
- **Reverb sounds smooth instead of tinny.** The reverb is rebuilt: a dense, soft tail without single echoes or hiss. Five presets (Room, Voice, Plate, Hall, Cathedral) and two new controls, tone and pre-delay. Existing projects keep their settings and sound softer and a little quieter at the same value.

### Deutsch

**Neu**
- **Wiedergabegeschwindigkeit im Player.** Ein kleines Menü in der Player-Leiste spielt die Vorschau mit 0,25× bis 2× ab, der Ton behält seine Tonhöhe. Projekt und Export bleiben unverändert.
- **Abspieltaste halten für 2×.** Wer die Leertaste während der Wiedergabe hält, sieht doppeltes Tempo, bis er loslässt; ein kurzer Druck pausiert wie bisher.

**Verbessert**
- **Hall klingt weich statt blechern.** Der Hall ist neu gebaut: ein dichter, weicher Ausklang ohne einzelne Echos und ohne Zischen. Fünf Vorlagen (Raum, Stimme, Platte, Hall, Kathedrale) und zwei neue Regler, Klangfarbe und Vorverzögerung. Bestehende Projekte behalten ihre Werte und klingen beim gleichen Wert weicher und etwas leiser.

## 0.20.1 – 2026-11-28

### English

**Fixed**
- **Bundled effects, transitions and elements no longer show twice after an update.** The update from 0.19.3 left the old pack folders beside the new ones; Cutline removes them at the next start.

### Deutsch

**Behoben**
- **Mitgelieferte Effekte, Übergänge und Elemente stehen nach einem Update nicht mehr doppelt in der Liste.** Das Update von 0.19.3 ließ die alten Paket-Ordner neben den neuen liegen; Cutline entfernt sie beim nächsten Start.

## 0.20.0 – 2026-11-28

### English

**Improved**
- **English throughout for English users.** Error messages, sample texts of text templates and the names of bundled effects, sounds and elements in file lists are now English in the English interface. German stays German.
- **Projects from earlier versions are converted when opened.** Bundled effects, transitions, sounds and elements got new internal names; Cutline updates an older project the first time you open it and keeps the file as it was next to it (name.cutline.v6). Versions up to 0.19.3 cannot open a project saved by this version.

**Fixed**
- **A canceled export is no longer logged as an error.**
- **MCP: an empty request gets an answer** instead of leaving the client waiting.

### Deutsch

**Verbessert**
- **Durchgehend Englisch für englische Nutzer.** Fehlermeldungen, Beispieltexte der Textvorlagen und die Namen mitgelieferter Effekte, Sounds und Elemente in Dateilisten sind in der englischen Oberfläche jetzt englisch. Deutsch bleibt deutsch.
- **Projekte aus früheren Versionen werden beim Öffnen umgestellt.** Mitgelieferte Effekte, Übergänge, Sounds und Elemente haben neue interne Namen; Cutline stellt ein älteres Projekt beim ersten Öffnen um und legt die Datei im alten Stand daneben (name.cutline.v6). Versionen bis 0.19.3 können ein mit dieser Version gespeichertes Projekt nicht öffnen.

**Behoben**
- **Ein abgebrochener Export steht nicht mehr als Fehler im Protokoll.**
- **MCP: Eine leere Anfrage bekommt eine Antwort,** statt den Client warten zu lassen.

## 0.19.3 – 2026-11-27

### English

**New**
- **Report a bug from the settings.** "Report a bug" under "About Cutline" sends your own words to the developer, with the log and, if you switch it on, an image of the window. Nothing is sent before you click "Send".

**Fixed**
- **Holding an arrow key steps smoothly again.** The picture jumped back and forth and flickered between sharp and soft, most of all when clip and project have different frame rates.

### Deutsch

**Neu**
- **Fehler aus den Einstellungen melden.** „Fehler melden“ unter „Über Cutline“ schickt deine eigenen Worte an den Entwickler, mit dem Protokoll und, wenn du es einschaltest, einem Bild des Fensters. Vor dem Klick auf „Senden“ wird nichts gesendet.

**Behoben**
- **Pfeiltaste halten läuft wieder flüssig.** Das Bild sprang vor und zurück und wechselte zwischen scharf und weich, vor allem wenn Clip und Projekt verschiedene Bildraten haben.

## 0.19.2 – 2026-11-27

### English

**Fixed**
- **SVG files can be imported.** An SVG added as media or dropped on the timeline stayed black; it now comes in as an image.
- **A file dropped on the timeline lands there.** After a click in the sound list it ended up in the sound library instead.
- **Enter in the resolution field keeps the typed value.** The number was thrown away when the field was confirmed with Enter.
- **Esc in the colour picker only closes the picker.** It also cleared the clip selection.
- **Cancelling a task no longer shows an error.** A red "Cancelled" message appeared after stopping tracking or another task.
- **Messages at the bottom are shown in full.** A longer message was cut off although the window had room.
- **Narrow window: the play button no longer covers its neighbours,** and the inspector no longer cuts off its value fields.
- **MCP: an invalid request gets an answer.** A list or a number instead of a request left the client waiting forever.
- **MCP: no changes while no project is open.** On the start screen, edits went into a project nobody could see and were reported as done.

### Deutsch

**Behoben**
- **SVG-Dateien lassen sich importieren.** Ein SVG als Medium oder auf die Zeitleiste gezogen blieb schwarz; es kommt jetzt als Bild herein.
- **Eine auf die Zeitleiste gezogene Datei landet dort.** Nach einem Klick in der Sound-Liste kam sie stattdessen in die Sound-Bibliothek.
- **Enter im Auflösungsfeld behält den getippten Wert.** Die Zahl ging verloren, wenn das Feld mit Enter bestätigt wurde.
- **Esc im Farbwähler schließt nur den Farbwähler.** Bisher wurde auch die Clip-Auswahl aufgehoben.
- **Abbrechen einer Aufgabe zeigt keinen Fehler mehr.** Nach dem Stoppen des Verfolgens oder einer anderen Aufgabe erschien eine rote Meldung „Abgebrochen“.
- **Meldungen unten werden ganz gezeigt.** Eine längere Meldung wurde abgeschnitten, obwohl das Fenster Platz hatte.
- **Schmales Fenster: Der Abspielknopf liegt nicht mehr über seinen Nachbarn,** und der Inspektor schneidet seine Wertfelder nicht mehr ab.
- **MCP: Eine ungültige Anfrage bekommt eine Antwort.** Eine Liste oder eine Zahl statt einer Anfrage ließ den Client endlos warten.
- **MCP: Keine Änderungen, solange kein Projekt geöffnet ist.** Auf dem Startbildschirm gingen Änderungen in ein unsichtbares Projekt und wurden als erledigt gemeldet.

## 0.19.1 – 2026-11-27

### English

**Improved**
- **Marking an object reacts faster.** The preview under the pointer no longer reads the frame from the file on every mouse move.
- **Tracking an object is faster with long-GOP files.** Tracking forwards reads the video in one go instead of seeking again every 30 frames.
- **Error reports are easier to read.** User and machine names are only removed as whole words, no longer in the middle of other words.

**Fixed**
- **Object cut-out: new marks are tracked.** After changing the marks and leaving the tool quickly, tracking sometimes did not start and the cut-out stayed empty.
- **Person cut-out starts again after switching it off and on quickly.** The mask was not computed when "Person" was chosen again while the cancelled run was still ending.
- **Updates: the download stops at 1 GB** instead of filling the memory if a server sends more than a package can be.

### Deutsch

**Verbessert**
- **Objekt markieren reagiert schneller.** Die Vorschau unter dem Zeiger liest das Bild nicht mehr bei jeder Mausbewegung neu aus der Datei.
- **Objekt verfolgen ist bei Dateien mit langen Bildgruppen schneller.** Vorwärts wird das Video in einem Zug gelesen statt alle 30 Bilder neu angesprungen.
- **Fehlerberichte sind besser lesbar.** Benutzer- und Rechnernamen werden nur als ganzes Wort entfernt, nicht mehr mitten in anderen Wörtern.

**Behoben**
- **Objekt-Freistellen: neue Markierungen werden verfolgt.** Nach dem Ändern der Markierung und schnellem Verlassen des Werkzeugs startete das Verfolgen manchmal nicht, die Freistellung blieb leer.
- **Personen-Freistellung startet nach schnellem Aus- und Einschalten wieder.** Die Maske wurde nicht berechnet, wenn „Person“ erneut gewählt wurde, während der abgebrochene Lauf noch auslief.
- **Updates: Der Download bricht bei 1 GB ab,** statt den Arbeitsspeicher zu füllen, wenn ein Server mehr sendet, als ein Paket groß sein kann.

## 0.19.0 – 2026-11-26

### English

**New**
- **Cut out any object.** Under Smart → Cut out there is now "Object" next to Person and Color: click the object in the player, click again to add parts, Alt+click or right-click to remove, drag a frame around it. Press Esc and Cutline follows the object through the clip in the background. It needs the model "SAM 2.1 Tiny" (Settings → Models, 83 MB). On Windows the optional "Graphics card acceleration" makes tracking many times faster; without it tracking runs on the processor and takes a few seconds per frame.
- **Masks for a part of a clip and for still images.** A mask can cover just the part of a file a clip uses. The inspector says when a mask is missing or a range is not tracked, and the export dialog warns before exporting without a finished mask.
- **Send error reports to the developer (optional).** Off by default; asked once during setup and switchable under Settings → About Cutline. After a crash, "Send to developer" sits next to "Export log" – also when the setting is off. Reports contain the version, the system, the error and the end of the log, with file names, paths, project names and user names removed.

**Improved**
- **Projects are saved in format 6.** Earlier versions of Cutline cannot open projects saved with this one.

**Fixed**
- **Cut-outs sit on the right frame in the preview.** At a paused position or when playback started in the middle of a clip, the preview used a later frame of the mask, so a person cut-out could lag behind or run ahead of the picture. The export was not affected.

### Deutsch

**Neu**
- **Beliebige Objekte freistellen.** Unter Smart → Freistellen gibt es neben Person und Farbe jetzt „Objekt“: Objekt im Player anklicken, weitere Klicks fügen Teile hinzu, Alt+Klick oder Rechtsklick nimmt weg, Ziehen legt einen Rahmen darum. Nach Esc verfolgt Cutline das Objekt im Hintergrund durch den Clip. Nötig ist das Modell „SAM 2.1 Tiny“ (Einstellungen → Modelle, 83 MB). Unter Windows macht die optionale „Grafikkarten-Beschleunigung“ das Verfolgen um ein Vielfaches schneller; ohne sie rechnet der Prozessor und braucht einige Sekunden je Bild.
- **Masken für einen Teil eines Clips und für Standbilder.** Eine Maske kann nur den Teil einer Datei abdecken, den ein Clip nutzt. Der Inspektor zeigt, wenn eine Maske fehlt oder ein Bereich nicht verfolgt ist, und der Export-Dialog warnt vor dem Export ohne fertige Maske.
- **Fehlerberichte an den Entwickler senden (freiwillig).** Standardmäßig aus; wird beim Einrichten einmal gefragt und lässt sich unter Einstellungen → Über Cutline schalten. Nach einem Absturz steht „An Entwickler senden“ neben „Protokoll exportieren“ – auch wenn die Einstellung aus ist. Berichte enthalten Version, System, Fehler und das Ende des Protokolls; Dateinamen, Pfade, Projektnamen und Benutzernamen werden entfernt.

**Verbessert**
- **Projekte werden im Format 6 gespeichert.** Ältere Cutline-Versionen können damit gespeicherte Projekte nicht öffnen.

**Behoben**
- **Freistellungen sitzen in der Vorschau auf dem richtigen Bild.** Im Stand oder wenn die Wiedergabe mitten im Clip begann, nahm die Vorschau ein späteres Bild der Maske; eine Personen-Freistellung konnte dem Bild nachhängen oder vorauslaufen. Der Export war nicht betroffen.

## 0.18.3 – 2026-11-26

### English

**Improved**
- **Reverb rings out after the clip.** The tail of the "Reverb" audio effect is no longer cut off at the end of the clip – in the preview and in the export.
- **Creating thousands of captions is fast.** Speech recognition on long videos and re-splitting lines no longer slow down with the number of captions.

**Fixed**
- **Animations in the export run on the same frame as in the preview.** Keyframes (opacity, position, scale, rotation), text animations and effect strength could be up to one frame early when a clip did not start exactly on a frame.
- **Archiving a project takes cut-out masks and LUT files along.** Before, the archived copy lost its person cut-outs and looks.

### Deutsch

**Verbessert**
- **Hall klingt nach dem Clip aus.** Der Ausklang des Audioeffekts „Hall“ wird am Clip-Ende nicht mehr abgeschnitten – in der Vorschau und im Export.
- **Tausende Untertitel anlegen geht schnell.** Spracherkennung bei langen Videos und das Neuaufteilen werden mit der Zahl der Untertitel nicht mehr langsamer.

**Behoben**
- **Animationen laufen im Export auf demselben Bild wie in der Vorschau.** Keyframes (Deckkraft, Position, Größe, Drehung), Textanimationen und Effektstärke konnten bis zu ein Bild zu früh kommen, wenn ein Clip nicht genau auf einem Bild begann.
- **Projekt archivieren nimmt Freistell-Masken und LUT-Dateien mit.** Vorher verlor die archivierte Kopie ihre Personen-Freistellung und Looks.

## 0.18.2 – 2026-11-26

### English

**Improved**
- **Smooth scrubbing for clips with color changes and effects.** Dragging the playhead over a clip with color adjustment, a filter, blur or a mask now shows the frames in between, as plain clips already did. Effects that change over time (shake, glitch, grain), stabilization and cut-out masks still load frame by frame.

**Fixed**
- **Karaoke highlight in the export switches on the same frame as in the preview.** It could be one frame late when the text clip did not start exactly on a frame.

### Deutsch

**Verbessert**
- **Flüssiges Scrubben bei Clips mit Farbänderungen und Effekten.** Beim Ziehen des Abspielkopfs über einen Clip mit Farbkorrektur, Filter, Weichzeichner oder Maske erscheinen jetzt die Bilder dazwischen, wie schon bei einfachen Clips. Effekte, die sich mit der Zeit ändern (Wackeln, Glitch, Körnung), Stabilisierung und Freistell-Masken laden weiter Bild für Bild.

**Behoben**
- **Die Karaoke-Hervorhebung schaltet im Export auf demselben Bild wie in der Vorschau.** Sie konnte ein Bild zu spät kommen, wenn der Textclip nicht genau auf einem Bild begann.

## 0.18.1 – 2026-11-26

### English

**Improved**
- **The captions list stays fast with thousands of captions.** It now draws only the rows you see, and follows the active caption during playback.

**Fixed**
- **Exports carry the same color tags from start to end.** Long projects could change their color information in the middle of the file (first none, then BT.709), and some platforms rejected such files. Every export is now marked Rec.709, limited range, throughout, and the picture is converted to match. Exports of projects without tagged video can look slightly different than before – that difference is the correction. An already exported file needs a new export.
- **Synchronize keeps clips on their track.** Synchronizing clips by sound could scatter them onto new tracks.
- **A new clip that is a hair too long for a gap fits into it** – the same rule as for moved clips.

### Deutsch

**Verbessert**
- **Die Untertitel-Liste bleibt mit Tausenden Untertiteln schnell.** Sie zeichnet nur noch die sichtbaren Zeilen und folgt beim Abspielen dem aktiven Untertitel.

**Behoben**
- **Exporte tragen von Anfang bis Ende dieselben Farbangaben.** Lange Projekte konnten ihre Farbinformationen mitten in der Datei wechseln (erst keine, dann BT.709); manche Plattformen lehnten solche Dateien ab. Jeder Export ist jetzt durchgehend als Rec.709, begrenzter Bereich, gekennzeichnet, und das Bild wird passend umgerechnet. Exporte von Projekten ohne gekennzeichnetes Video können etwas anders aussehen als bisher – dieser Unterschied ist die Korrektur. Eine schon exportierte Datei muss neu exportiert werden.
- **Synchronisieren lässt Clips auf ihrer Spur.** Beim Synchronisieren nach Ton konnten Clips auf neue Spuren verstreut werden.
- **Ein neuer Clip, der um Haaresbreite zu lang für eine Lücke ist, passt hinein** – dieselbe Regel wie bei verschobenen Clips.

## 0.18.0 – 2026-11-22

### English

**New**
- **Soft text shadow.** A "Softness" slider under the shadow settings blurs the shadow – also for bold, italic and karaoke text.

**Improved**
- **Scrubbing follows the playhead.** Dragging the playhead or holding the arrow keys now shows the frames in between instead of waiting for the mouse to rest. Cutline keeps about a second of frames around the playhead in memory, so stepping back and forth is immediate. It works best with preview copies (proxies) switched on; 4K files without one still load frame by frame.

**Fixed**
- **Text shadows in the export are as dark as set.** Over video the exported shadow was much fainter than in the preview (60 % looked like 36 %). Exports now match the preview, so shadows come out darker than in earlier versions.

### Deutsch

**Neu**
- **Weicher Textschatten.** Ein Regler „Weichheit“ bei den Schatten-Einstellungen zeichnet den Schatten weich – auch bei fettem, kursivem und Karaoke-Text.

**Verbessert**
- **Die Vorschau folgt dem Abspielkopf.** Beim Ziehen des Abspielkopfs oder bei gehaltener Pfeiltaste erscheinen jetzt die Bilder dazwischen, statt erst wenn die Maus ruht. Cutline hält etwa eine Sekunde Bilder um den Abspielkopf im Speicher, darum geht bildweises Vor und Zurück sofort. Am besten mit eingeschalteten Vorschaukopien (Proxys); 4K-Dateien ohne Proxy laden weiter Bild für Bild.

**Behoben**
- **Textschatten sind im Export so dunkel wie eingestellt.** Über Video war der exportierte Schatten viel blasser als in der Vorschau (60 % sah aus wie 36 %). Der Export entspricht jetzt der Vorschau; Schatten kommen dadurch dunkler heraus als in früheren Versionen.

## 0.17.1 – 2026-11-22

### English

**Fixed**
- **No more "Invalid duration" error flood after generating captions.** With very short captions in the list, the error appeared many times per second. The list no longer changes captions on its own.
- **Captions: no words lost, one undo step.** Words that fell on the same instant as the next line are kept, and one undo removes the generated captions together with their track.
- **The same message is shown once** instead of stacking up while it is still on screen.

### Deutsch

**Behoben**
- **Keine Fehlerflut „Ungültige Dauer“ mehr nach dem Erzeugen von Untertiteln.** Bei sehr kurzen Untertiteln in der Liste erschien der Fehler viele Male pro Sekunde. Die Liste ändert Untertitel nicht mehr von selbst.
- **Untertitel: keine verlorenen Wörter, ein Rückgängig-Schritt.** Wörter, die auf denselben Moment fielen wie die nächste Zeile, bleiben erhalten, und ein Rückgängig entfernt die erzeugten Untertitel samt Spur.
- **Dieselbe Meldung erscheint einmal**, statt sich zu stapeln, solange sie noch zu sehen ist.

## 0.17.0 – 2026-11-22

### English

**New**
- **Adjustable text shadow.** With "Shadow" on, the Text tab shows color, opacity, distance and angle. Texts you already have keep their shadow.
- **Search in the font list.** The font menu opens with a search field: type to filter, arrow keys and Enter to choose. Fonts you used recently are at the top. The Brand Kit uses the same menu.

**Improved**
- **The text shadow in the preview matches the export** – same distance and darkness at every zoom.

**Fixed**
- **No more sound drop-outs while adjusting during playback.** Changing volume, fades, mute, solo or an audio effect while playing no longer silences the sound for a moment; the change fades in shortly after.
- **Dropping a clip from the media list or a file right behind another clip** lets it sit exactly at that clip’s end on the same track.

### Deutsch

**Neu**
- **Einstellbarer Textschatten.** Ist „Schatten“ an, zeigt der Reiter Text Farbe, Deckkraft, Abstand und Winkel. Vorhandene Texte behalten ihren Schatten.
- **Suche in der Schriftliste.** Das Schriftmenü öffnet mit einem Suchfeld: tippen filtert, Pfeiltasten und Enter wählen. Zuletzt benutzte Schriften stehen oben. Das Brand Kit nutzt dasselbe Menü.

**Verbessert**
- **Der Textschatten in der Vorschau entspricht dem Export** – gleicher Abstand und gleiche Dunkelheit bei jedem Zoom.

**Behoben**
- **Keine Ton-Aussetzer mehr beim Einstellen während der Wiedergabe.** Lautstärke, Blenden, Stumm, Solo oder einen Audioeffekt beim Abspielen zu ändern lässt den Ton nicht mehr kurz verstummen; die Änderung blendet kurz danach ein.
- **Einen Clip aus der Medienliste oder eine Datei direkt hinter einen anderen Clip legen** setzt ihn genau an dessen Ende auf dieselbe Spur.

## 0.16.1 – 2026-11-22

### English

**Fixed**
- **Transparent videos stay transparent.** Files with an alpha channel – ProRes 4444, Animation and PNG in MOV, WebM with transparency – no longer lose it in the preview or the export. They are shown from the original instead of a preview copy.
- **A clip trimmed to the size of a gap fits into it.** Trimming an edge until it snaps keeps it exactly on the neighbour, and a clip that is a hair too long for a gap is shortened by that hair when you drop it in. Before, it landed on a new track.

### Deutsch

**Behoben**
- **Transparente Videos bleiben transparent.** Dateien mit Alphakanal – ProRes 4444, Animation und PNG in MOV, WebM mit Transparenz – verlieren ihn nicht mehr, weder in der Vorschau noch im Export. Sie werden aus dem Original gezeigt statt aus einer Vorschaukopie.
- **Ein auf Lückengröße geschnittener Clip passt in die Lücke.** Eine eingerastete Kante bleibt beim Trimmen genau am Nachbarn, und ein Clip, der um Haaresbreite zu lang für eine Lücke ist, wird beim Ablegen um dieses Stück gekürzt. Vorher landete er auf einer neuen Spur.

## 0.16.0 – 2026-11-22

### English

**New**
- **Reverb for sound.** The Audio tab has a "Reverb" slider and, once it is on, "Room size" – from a small room to a large hall.
- **Strength for the audio tools and filters.** Rumble, hum, clicks, voice enhancement and the audio and voice filters each get a "Strength" slider while they are on. Projects you already have sound as before.
- **Green screen with background effects.** A keyed clip can now have a blurred background, a background color or an outline, like a cut-out person – also on images.
- **Edge controls for cutouts.** "Soft edge", "Shift edge" and "Invert" work for cut-out people and for green screen.

**Improved**
- **One place for cutouts.** The Smart tab has one "Cutout" area with Off / Person / Color instead of two separate sections. The outline can now be shown without the background there too.
- **Moving a large selection is smooth.** Dragging thousands of selected clips no longer makes the timeline stutter.

**Fixed**
- **The selection rectangle follows the timeline while it scrolls.** Its start stays where you began, so clips that scroll out of view stay selected.
- **Cancelling a person cutout** no longer leaves an unfinished mask file behind.

### Deutsch

**Neu**
- **Hall für den Ton.** Im Reiter Audio gibt es den Regler „Hall“ und, sobald er an ist, „Raumgröße“ – vom kleinen Raum bis zur großen Halle.
- **Stärke für Audio-Werkzeuge und Filter.** Rumpeln, Brummen, Klicks, Stimme hervorheben sowie die Klang- und Stimmfilter haben je einen Regler „Stärke“, solange sie an sind. Vorhandene Projekte klingen wie bisher.
- **Greenscreen mit Hintergrund-Effekten.** Ein Clip mit Farbschlüssel kann jetzt einen weichen Hintergrund, eine Hintergrundfarbe oder einen Umriss bekommen, wie eine freigestellte Person – auch bei Bildern.
- **Kanten-Regler fürs Freistellen.** „Weiche Kante“, „Kantenlage“ und „Umkehren“ gelten für freigestellte Personen und für Greenscreen.

**Verbessert**
- **Ein Bereich fürs Freistellen.** Der Reiter Smart hat einen Bereich „Freistellen“ mit Aus / Person / Farbe statt zwei getrennter Abschnitte. Der Umriss lässt sich dort jetzt auch ohne Hintergrund zeigen.
- **Große Auswahl verschieben läuft flüssig.** Beim Ziehen tausender ausgewählter Clips ruckelt die Zeitleiste nicht mehr.

**Behoben**
- **Der Auswahlrahmen folgt der Zeitleiste beim Rollen.** Sein Anfang bleibt dort, wo man begonnen hat; Clips, die aus dem Bild rollen, bleiben ausgewählt.
- **Abbrechen beim Freistellen einer Person** lässt keine halbfertige Maskendatei mehr liegen.

## 0.15.4 – 2026-11-21

### English

**Fixed**
- **Cuts in a range or part export sit on the right frame.** When only an In/Out range or parts were exported, a cut could come one frame later than in the preview.
- **Effects and filters start and end on the right frame in the export.** An effect could start one frame late or stay one frame too long, into the next clip.
- **Stacked clips pushed onto new tracks keep their order.** When a moved selection ran into other clips, clips lying on top of each other could swap places.
- **Q and W with a locked track in the selection** cut the other selected clips instead of doing nothing.
- **Q and W no longer leave tiny leftover clips** when a clip edge lies right next to the playhead.
- **Stepping frame by frame lands exactly on the frame.** After many steps with the arrow keys the paused preview could still show the clip before a cut although the timecode already stood on it.

### Deutsch

**Behoben**
- **Schnitte im Bereichs- und Teile-Export liegen auf dem richtigen Bild.** Wurde nur ein In/Out-Bereich oder in Teilen exportiert, konnte ein Schnitt ein Bild später kommen als in der Vorschau.
- **Effekte und Filter beginnen und enden im Export auf dem richtigen Bild.** Ein Effekt konnte ein Bild zu spät beginnen oder ein Bild zu lang stehen, bis in den nächsten Clip.
- **Übereinander liegende Clips behalten auf neuen Spuren ihre Reihenfolge.** Stieß eine verschobene Auswahl an andere Clips, konnten übereinander liegende Clips die Plätze tauschen.
- **Q und W mit einer gesperrten Spur in der Auswahl** schneiden die übrigen gewählten Clips, statt nichts zu tun.
- **Q und W lassen keine winzigen Restclips mehr stehen**, wenn eine Clipkante direkt neben dem Abspielkopf liegt.
- **Bildweises Weiterschalten landet genau auf dem Bild.** Nach vielen Schritten mit den Pfeiltasten konnte die Vorschau im Standbild an einem Schnitt noch den alten Clip zeigen, obwohl der Timecode schon darauf stand.

## 0.15.3 – 2026-11-21

### English

**New**
- **Scrollbar in the timeline.** A slim bar at the bottom of the timeline moves the view left and right. It can be switched off in Settings → General.
- **Closing can lead to your projects.** With "Go to projects when closing" switched on in Settings → General, the window’s X saves the project and opens the project overview instead of quitting. A second X quits.
- **2K export.** The export list names 2560×1440 "2K (1440p)", and a target file size now steps a 4K project down to 1440p before 1080p.

**Improved**
- **Zooming the timeline keeps the playhead in place** instead of the spot under the mouse – with the wheel, the slider and the buttons.
- **Trimming by dragging shows the result live.** Thumbnails and waveform stay where they are and are cut away while you drag, not only when you let go.

**Fixed**
- **No more black frames at cuts in the exported file.** Between clips sitting edge to edge, the export could show a single black frame that the preview never showed. Export and preview now use the same rule for which clip owns a frame. Just export the project again.
- **Extracting audio from a video with several audio tracks.** Extracting one track no longer mutes the others, and a second extracted track is no longer silent. Projects edited before this fix keep their muted clips – raise the volume once.
- **Moving several selected clips** keeps them on their tracks as one block. Before, the clips could be scattered onto new tracks.
- **Moving a mixed selection to other tracks** works: video clips move within the video tracks, audio clips within the audio tracks, all together or not at all.
- **Dropping a clip next to another on a different track** lets it snap exactly and stay there, also into a gap it fits exactly. Before, it could jump back to its old track.
- **Q and W with several clips selected** cut every selected clip under the playhead, not only one.
- **Splitting several selected clips** keeps all of them selected afterwards.

### Deutsch

**Neu**
- **Scrollleiste in der Zeitleiste.** Eine schmale Leiste am unteren Rand der Zeitleiste verschiebt die Ansicht nach links und rechts. Ausschalten geht unter Einstellungen → Allgemein.
- **Schließen kann zur Projektübersicht führen.** Ist „Beim Schließen zur Projektübersicht“ unter Einstellungen → Allgemein eingeschaltet, speichert das X des Fensters das Projekt und öffnet die Projektübersicht, statt Cutline zu beenden. Ein zweites X beendet.
- **2K-Export.** Die Exportliste nennt 2560×1440 „2K (1440p)“, und eine Zielgröße stuft ein 4K-Projekt jetzt erst auf 1440p herunter, dann auf 1080p.

**Verbessert**
- **Zoomen in der Zeitleiste hält den Abspielkopf an seiner Stelle** statt die Stelle unter der Maus – mit Mausrad, Regler und Knöpfen.
- **Trimmen durch Ziehen zeigt das Ergebnis sofort.** Vorschaubilder und Wellenform bleiben stehen und werden beim Ziehen abgeschnitten, nicht erst beim Loslassen.

**Behoben**
- **Keine schwarzen Bilder mehr an Schnitten in der exportierten Datei.** Zwischen aneinanderliegenden Clips konnte der Export ein einzelnes schwarzes Bild zeigen, das die Vorschau nie zeigte. Export und Vorschau entscheiden jetzt nach derselben Regel, welcher Clip ein Bild zeigt. Einfach das Projekt neu exportieren.
- **Ton extrahieren bei Videos mit mehreren Tonspuren.** Das Extrahieren einer Spur schaltet die anderen nicht mehr stumm, und eine zweite extrahierte Spur ist nicht mehr lautlos. Projekte, die vor diesem Fix bearbeitet wurden, behalten ihre stummen Clips – dort einmal die Lautstärke hochziehen.
- **Mehrere ausgewählte Clips verschieben** hält sie als Block auf ihren Spuren. Vorher konnten die Clips auf neue Spuren verstreut werden.
- **Eine gemischte Auswahl in andere Spuren verschieben** geht: Videoclips wandern innerhalb der Videospuren, Audioclips innerhalb der Audiospuren, alle zusammen oder gar nicht.
- **Einen Clip neben einen anderen auf einer anderen Spur legen** lässt ihn genau einrasten und dort bleiben, auch in einer Lücke, in die er genau passt. Vorher konnte er auf seine alte Spur zurückspringen.
- **Q und W bei mehreren ausgewählten Clips** schneiden jeden ausgewählten Clip unter dem Abspielkopf, nicht nur einen.
- **Mehrere ausgewählte Clips teilen** lässt danach alle ausgewählt.

## 0.15.2 – 2026-11-20

### English

**Improved**
- **Large projects open and export more smoothly.** Thumbnails and waveforms appear sooner, long recordings need far less memory, the export window no longer slows down with many clips, and Cutline checks your files less often in the background.
- **Archives can be moved.** An archived project finds its media and fonts again after you move or copy the folder.
- **Leftovers of a crashed export are removed at the next start**, so they no longer block the next export.

**Fixed**
- **Two windows, one project.** A second window on the same project no longer saves over the first one. It keeps its own changes in a backup instead.
- **Projects from a newer Cutline** are no longer opened by an older version, which could silently drop newer edits. Cutline asks you to update.
- **Automation mode (MCP)** no longer writes an old state over a project you edited in the meantime.
- **Relink by folder** only links a file when its name is unambiguous. Before, it could pick the wrong clip with the same name.
- **Renaming or moving something in the library** no longer breaks the open project.
- **Importing a second recordings ZIP** with the same name no longer overwrites the first.
- **CapCut import** keeps speeds above 10× and fades the way the editor does.
- **The exported log** no longer shows parts of file names that contain spaces.
- **The first export after starting** waits a moment for your graphics card instead of quietly using the slower software encoder.
- **Saving** reports a failure every time you press Save, not just once a minute.
- **Pausing a reversed clip** now shows exactly the frame under the playhead. On a slow disk it could stay on a neighbouring frame.

### Deutsch

**Verbessert**
- **Große Projekte öffnen und exportieren flüssiger.** Vorschaubilder und Wellenformen erscheinen früher, lange Aufnahmen brauchen viel weniger Speicher, das Export-Fenster wird bei vielen Clips nicht mehr zäh, und Cutline prüft deine Dateien im Hintergrund seltener.
- **Archive lassen sich verschieben.** Ein archiviertes Projekt findet Medien und Schriften wieder, nachdem du den Ordner verschoben oder kopiert hast.
- **Reste eines abgestürzten Exports verschwinden beim nächsten Start** und blockieren den nächsten Export nicht mehr.

**Behoben**
- **Zwei Fenster, ein Projekt.** Ein zweites Fenster am selben Projekt speichert nicht mehr über das erste. Es sichert seine Änderungen stattdessen in einer Sicherung.
- **Projekte aus einer neueren Cutline-Version** öffnet eine ältere Version nicht mehr – dabei konnten neuere Änderungen still verloren gehen. Cutline bittet um ein Update.
- **Automations-Modus (MCP)** schreibt keinen alten Stand mehr über ein Projekt, das du inzwischen bearbeitet hast.
- **Neu verknüpfen per Ordner** verknüpft nur noch, wenn der Dateiname eindeutig ist. Vorher konnte der falsche Clip mit gleichem Namen landen.
- **Umbenennen oder Verschieben in der Bibliothek** bricht das offene Projekt nicht mehr.
- **Import einer zweiten Aufnahmen-ZIP** mit gleichem Namen überschreibt die erste nicht mehr.
- **CapCut-Import** behält Tempo über 10× und Blenden so, wie der Editor sie kennt.
- **Das exportierte Protokoll** zeigt keine Teile von Dateinamen mit Leerzeichen mehr.
- **Der erste Export nach dem Start** wartet kurz auf die Grafikkarte, statt still den langsameren Software-Encoder zu nehmen.
- **Speichern** meldet einen Fehler bei jedem Druck auf Speichern, nicht nur einmal pro Minute.
- **Pause auf einem Rückwärts-Clip** zeigt jetzt genau das Bild unter dem Abspielkopf. Auf langsamen Platten konnte ein Nachbarbild stehen bleiben.

## 0.15.1 – 2026-11-20

### English

**Fixed**
- **No more stutter while proxies are still being made.** When playback ran out of the finished part of a proxy, the picture could fall more than a second behind the sound and the quality dropped. The switch to the original file now happens at the right moment.

### Deutsch

**Behoben**
- **Kein Haken mehr, während Proxys noch entstehen.** Lief die Wiedergabe aus dem fertigen Teil eines Proxys heraus, konnte das Bild über eine Sekunde hinter den Ton fallen und die Qualität sank. Der Wechsel zur Originaldatei kommt jetzt im richtigen Moment.

## 0.15.0 – 2026-11-20

### English

**New**
- **Auto reframe in the export.** When you export in another aspect ratio, "Image" has a third choice next to Fill and Fit: Auto reframe moves the crop along with the action in the picture. Your project stays as it is.

**Improved**
- **Reversed clips play smoothly.** Reversed video without a proxy now plays at full speed up to 1080p instead of a few pictures per second.
- **4K starts at once.** A 4K clip without a proxy shows its first picture right when you press Play, once the playhead has rested on it for a moment.
- **Linux: FFmpeg included.** The Linux package now brings its own FFmpeg, so nothing has to be installed first.

**Fixed**
- **Picture and sound start together.** When the sound needed longer to load than the picture, playback started without it and the sound came in late or out of step. Playback now waits a moment for the sound.
- **Split at markers** stops at 50 parts, like the other ways to split.

### Deutsch

**Neu**
- **Auto-Reframe im Export.** Beim Export in einem anderen Seitenverhältnis hat „Bild“ eine dritte Wahl neben Füllen und Einpassen: Auto-Reframe führt den Ausschnitt mit dem Geschehen im Bild mit. Dein Projekt bleibt, wie es ist.

**Verbessert**
- **Rückwärts-Clips laufen flüssig.** Rückwärts laufendes Video ohne Proxy spielt bis 1080p jetzt in voller Geschwindigkeit statt mit wenigen Bildern pro Sekunde.
- **4K startet sofort.** Ein 4K-Clip ohne Proxy zeigt sein erstes Bild direkt beim Druck auf Play, sobald der Abspielkopf kurz darauf geruht hat.
- **Linux: FFmpeg ist dabei.** Das Linux-Paket bringt sein eigenes FFmpeg mit, vorher muss nichts mehr installiert werden.

**Behoben**
- **Bild und Ton starten zusammen.** Brauchte der Ton länger zum Laden als das Bild, lief die Wiedergabe ohne ihn los und der Ton kam verspätet oder versetzt. Die Wiedergabe wartet jetzt kurz auf den Ton.
- **Aufteilen an Markern** hört bei 50 Teilen auf, wie die anderen Arten.

## 0.14.0 – 2026-11-20

### English

**New**
- **Split into parts.** The export window can cut a video into several files in one go – by count, by length or at your markers. The parts land in their own folder, numbered in order, ready to upload one by one.
- **File size.** Choose "At most 10 MB" (or 25, 50, 100, or your own number) in the export window and the file stays under it. If the size is too small for the resolution, Cutline exports a smaller picture and says so.
- **Playback volume.** The speaker next to the time in the player sets how loud Cutline plays – click to mute, hover for the slider, or use the mouse wheel. Your project and the export are not changed.
- **Export in another aspect ratio.** The export window can turn a 16:9 project into a real 9:16, 1:1 or 4:5 file. "Fill" crops the sides, "Fit" keeps the whole picture and puts a blurred copy behind it. Titles and overlays stay in the picture. Picking a platform sets its ratio for you.

### Deutsch

**Neu**
- **In Teile aufteilen.** Das Export-Fenster zerlegt ein Video in einem Zug in mehrere Dateien – nach Anzahl, nach Länge oder an deinen Markern. Die Teile landen in einem eigenen Ordner, der Reihe nach nummeriert, fertig zum einzelnen Hochladen.
- **Dateigröße.** Wähle im Export-Fenster „Höchstens 10 MB“ (oder 25, 50, 100 oder eine eigene Zahl), und die Datei bleibt darunter. Reicht die Größe nicht für die Auflösung, exportiert Cutline ein kleineres Bild und sagt das an.
- **Lautstärke der Wiedergabe.** Der Lautsprecher neben der Zeit im Player stellt ein, wie laut Cutline abspielt – Klick für stumm, drüberfahren für den Regler, oder das Mausrad. Projekt und Export bleiben unverändert.
- **Export in anderem Seitenverhältnis.** Das Export-Fenster macht aus einem 16:9-Projekt eine echte 9:16-, 1:1- oder 4:5-Datei. „Füllen“ schneidet die Seiten ab, „Einpassen“ behält das ganze Bild und legt eine weichgezeichnete Kopie dahinter. Titel und Overlays bleiben im Bild. Die Wahl einer Plattform stellt ihr Verhältnis gleich mit ein.

## 0.13.0 – 2026-11-19

### English

**New**
- **Crop.** Cut away the edges of any video or image: four sliders under Basic → Crop, or drag the bars at the edges right in the player. The rest of the picture stays where it is.
- **Command search.** Ctrl+K opens a search for every command of the editor, including everything from the menu and the Quick Actions. Type a few letters, press Enter. It shows the shortcut next to each command.
- **Layouts.** Split screen for two, three or four clips and picture-in-picture in any corner, in one click: Quick Actions → Layout. Each clip is scaled and cropped to fill its cell.
- **Export queue.** "Add to queue" in the export window lines up several exports – other formats, other names, other projects. They run one after another while you keep editing.
- **Thumbnail tool.** Quick Actions → Thumbnail: pick the frame, cut out the person with an outline, blur or darken the background, add a title from a template, and save a 1280×720 PNG.
- **Karaoke captions.** Two new caption styles highlight the word that is being spoken. Any text clip can switch it on in the inspector; the highlight colour is yours to choose.
- **Censor.** Smart → Censor: drag a frame around a face, a licence plate or a name, and the pixelated or blurred area follows it through the clip. Several areas per clip are possible.
- **Brand Kit.** Keep your colours, fonts and logo in Settings → Brand Kit. The colours appear next to every colour picker, the fonts at the top of the font list, and "Insert logo" puts the logo in the corner for the whole video.

**Improved**
- The menu shows your own shortcuts, and every menu command can be given one under Settings → Keyboard shortcuts.
- Text lines in the exported video are spaced exactly as in the preview.

**Fixed**
- Text with several lines showed a small box at the end of each line in the exported video.
- A shortcut of your own could end up on two commands when a new version added a default with the same key.
- A finished export was listed under the project that happened to be open instead of the one it came from.

### Deutsch

**Neu**
- **Zuschnitt.** Schneide die Ränder von Videos und Bildern weg: vier Regler unter Basis → Zuschnitt, oder ziehe die Balken an den Kanten direkt im Player. Der Rest des Bilds bleibt an seiner Stelle.
- **Befehlssuche.** Strg+K öffnet eine Suche über alle Befehle des Editors, auch alles aus dem Menü und den Schnellaktionen. Ein paar Buchstaben tippen, Enter drücken. Neben jedem Befehl steht seine Taste.
- **Layouts.** Splitscreen für zwei, drei oder vier Clips und Bild-in-Bild in jeder Ecke, mit einem Klick: Schnellaktionen → Layout. Jeder Clip wird so skaliert und zugeschnitten, dass er sein Feld füllt.
- **Export-Warteschlange.** „In Warteschlange“ im Export-Fenster reiht mehrere Exporte ein – andere Formate, andere Namen, andere Projekte. Sie laufen nacheinander, während du weiterschneidest.
- **Thumbnail-Werkzeug.** Schnellaktionen → Thumbnail: Bild wählen, Person mit Kontur freistellen, Hintergrund weichzeichnen oder abdunkeln, Titel aus einer Vorlage dazu, als PNG in 1280×720 speichern.
- **Karaoke-Untertitel.** Zwei neue Untertitel-Stile heben das gerade gesprochene Wort hervor. Jeder Text-Clip kann das im Inspektor einschalten; die Farbe der Hervorhebung wählst du selbst.
- **Zensieren.** Smart → Zensieren: Rahmen um ein Gesicht, ein Kennzeichen oder einen Namen ziehen, und die verpixelte oder weichgezeichnete Fläche folgt dem Motiv durch den Clip. Mehrere Flächen je Clip sind möglich.
- **Brand Kit.** Deine Farben, Schriften und dein Logo an einer Stelle: Einstellungen → Brand Kit. Die Farben stehen neben jedem Farbwähler, die Schriften oben in der Schriftliste, und „Logo einfügen“ setzt das Logo für das ganze Video in die Ecke.

**Verbessert**
- Das Menü zeigt deine eigenen Tastenkürzel, und jeder Menübefehl kann unter Einstellungen → Tastenkürzel eine Taste bekommen.
- Textzeilen stehen im exportierten Video genau so weit auseinander wie in der Vorschau.

**Behoben**
- Text mit mehreren Zeilen zeigte im exportierten Video ein kleines Kästchen am Ende jeder Zeile.
- Ein eigenes Tastenkürzel konnte auf zwei Befehlen landen, wenn eine neue Version dieselbe Taste als Standard vergab.
- Ein fertiger Export wurde dem gerade geöffneten Projekt zugeordnet statt dem, aus dem er stammt.

## 0.12.2 – 2026-11-19

### English

**Improved**
- The exported log now has one line per playback (time to the first picture and sound, dropped frames). That makes playback problems much easier to track down.

**Fixed**
- Collapsed tracks and track heights are saved with the project.
- Quick Actions remember the values you set, and the safe area stays on after a restart.
- Typing a start or duration for a clip can no longer push it over its neighbour.
- Fades shrink with the clip when a speed change or trimming makes it shorter.
- CapCut import: nonsense numbers in a draft no longer produce broken clips.
- Story tools: a dialogue box inserted right before another text ends where that one starts instead of failing.
- Rolling a cut to the left works between text, image and effect clips.

### Deutsch

**Verbessert**
- Das exportierte Protokoll enthält jetzt eine Zeile je Wiedergabe (Zeit bis zum ersten Bild und Ton, verworfene Bilder). Damit lassen sich Wiedergabe-Probleme viel leichter eingrenzen.

**Behoben**
- Eingeklappte Spuren und Spurhöhen werden mit dem Projekt gespeichert.
- Schnellaktionen merken sich die eingestellten Werte, und die Safe-Area bleibt nach einem Neustart an.
- Ein getippter Start oder eine getippte Dauer kann einen Clip nicht mehr über seinen Nachbarn schieben.
- Blenden schrumpfen mit, wenn ein Clip durch Tempo oder Trimmen kürzer wird.
- CapCut-Import: unsinnige Zahlen in einem Entwurf ergeben keine kaputten Clips mehr.
- Story-Werkzeuge: Eine Dialogbox direkt vor einem anderen Text endet an dessen Anfang, statt zu scheitern.
- Einen Schnitt nach links rollen klappt jetzt auch zwischen Text-, Bild- und Effekt-Clips.

## 0.12.1 – 2026-11-17

### English

**Fixed**
- Dragging files in from the file explorer now scrolls the timeline at its edges, like dragging clips does.
- Esc in a value field only discards the typed value; the clip stays selected.
- A stock or Epidemic Sound download that was still running when you switched projects is no longer inserted into the other project.

### Deutsch

**Behoben**
- Beim Ziehen von Dateien aus dem Explorer rollt die Zeitleiste am Rand mit, wie beim Ziehen von Clips.
- Esc in einem Wertfeld verwirft nur die Eingabe; der Clip bleibt ausgewählt.
- Ein Stock- oder Epidemic-Sound-Download, der beim Projektwechsel noch lief, wird nicht mehr in das andere Projekt eingefügt.

## 0.12.0 – 2026-11-17

### English

**New**
- **Rebuilt player.** Playback starts right away, picture and sound stay in sync, and cutting while it plays no longer stalls the picture. If the computer gets busy, the preview quality drops automatically (shown as ½ or ¼ in the player) and comes back when you stop. Can be switched off under Settings → Performance.
- **Proxies in pieces.** A proxy is usable seconds after the import – the part at the playhead is built first, a thin line at the bottom of the clip shows what is ready. Building continues after a restart instead of starting over.
- **Drop files straight into the timeline.** Drag videos, images and audio from the file explorer onto the timeline; a preview shows where they land. Several files line up one after another, as one undo step.
- **Guided import for large projects.** Importing a CapCut or Final Cut project shows each step with a counter and can be cancelled. At the end you see what was imported and what was not. Clips whose file is missing are kept and can be relinked. Nested (compound) clips are resolved.
- **Audio track per clip.** For files with several audio tracks, pick the one to play in the inspector. CapCut projects with separated original sound and muted tracks now import with the right sound.
- **Export of very large projects.** Projects with thousands of clips are exported in sections and joined at the end – before, the export could fail to start.
- **Tracks.** Dropping a clip on a track of the wrong kind creates a matching track right there. Reorder tracks by dragging the track header. The "+" above the tracks adds one.
- **Zoom out further.** The whole project fits with free room at both ends; the ruler goes up to hours.
- **Log export.** Settings → About exports the log of the last 24 hours for troubleshooting – without project names, file paths or keys.
- **What's new.** The update window shows the changes of each version in plain words.
- **Hardware encoding on more computers.** Besides NVIDIA, Intel and AMD encoders, Cutline can now use the encoder built into Windows, so older graphics cards encode in hardware again. Settings → Performance → "Hardware encoding" picks the way: automatic, one of the encoders found, or software.

**Improved**
- Opening, saving and autosaving large projects run in the background – no more frozen window. Leaving a project waits until it is really saved.
- The timeline draws far faster with hundreds of clips; clips glide to their new place, zoom and scrolling are smooth.
- Track names of text and effect tracks line up with the others.
- Media tiles show their picture first; the scrub strip follows.
- Epidemic Sound: downloaded tracks are kept and reused in other projects; clearer messages when the sign-in expired or a limit is reached.
- Whisper subtitles work when the user folder contains an apostrophe.
- One-time note when hardware encoding is only unavailable because the graphics driver is outdated.
- Subtitles: choose the speech recognition (automatic, Parakeet or Whisper).
- Numbers follow the language: a decimal comma in German, also when typing values.
- Whisper subtitles work out of the box on Windows – the bundled FFmpeg now includes what they need.
- Linux: works with the FFmpeg 7 of current distributions; a note appears at start if the installed FFmpeg is too old.

**Fixed**
- Sound could be silent after importing a large CapCut project.
- Slideshows with more than 150 photos and transitions can be exported.
- "Zoom pulse" played at half speed in 60 fps projects.
- Linux: transition previews stayed empty, a clip's last frame did not hold, and shader transitions fell back to a simple one in the export.
- Proxies of files whose video starts later than their audio were off by a few frames.
- An export range starting in the middle of an effect clip no longer jumps.
- Voice recordings no longer lose audio when the disk is briefly busy.
- "Create new token" no longer switches MCP off.
- Tab and arrow keys work again on buttons and sliders; the space bar still starts playback.
- Several rare cases in which changes or files could be lost (full disk, unplugged drive, two actions at once).

### Deutsch

**Neu**
- **Neuer Player.** Die Wiedergabe startet sofort, Bild und Ton bleiben synchron, und Schneiden während des Abspielens hält das Bild nicht mehr an. Wird der Rechner knapp, sinkt die Vorschauqualität automatisch (im Player als ½ oder ¼ zu sehen) und kommt im Stand zurück. Abschaltbar unter Einstellungen → Leistung.
- **Proxys in Stücken.** Ein Proxy ist Sekunden nach dem Import nutzbar – die Stelle am Playhead wird zuerst gebaut, eine dünne Linie unten am Clip zeigt, was fertig ist. Nach einem Neustart geht der Bau weiter, statt von vorn zu beginnen.
- **Dateien direkt in die Zeitleiste ziehen.** Videos, Bilder und Ton aus dem Explorer auf die Zeitleiste ziehen; eine Vorschau zeigt, wo sie landen. Mehrere Dateien reihen sich hintereinander, als ein Rückgängig-Schritt.
- **Geführter Import großer Projekte.** Der Import eines CapCut- oder Final-Cut-Projekts zeigt jeden Schritt mit Zähler und lässt sich abbrechen. Am Ende steht, was übernommen wurde und was nicht. Clips, deren Datei fehlt, bleiben erhalten und lassen sich neu verknüpfen. Zusammengesetzte Clips werden aufgelöst.
- **Tonspur je Clip.** Bei Dateien mit mehreren Tonspuren wählst du im Inspektor, welche spielt. CapCut-Projekte mit getrenntem Originalton und stummen Spuren kommen jetzt mit dem richtigen Ton an.
- **Export sehr großer Projekte.** Projekte mit tausenden Clips werden in Abschnitten exportiert und am Ende zusammengefügt – vorher konnte der Export gar nicht starten.
- **Spuren.** Ein Clip auf einer Spur der falschen Art legt genau dort eine passende Spur an. Spuren lassen sich am Spurkopf umsortieren. Das „+" über den Spuren fügt eine hinzu.
- **Weiter herauszoomen.** Das ganze Projekt passt mit freiem Platz an beiden Enden; das Lineal reicht bis Stunden.
- **Protokoll exportieren.** Einstellungen → Über exportiert das Protokoll der letzten 24 Stunden zur Fehlersuche – ohne Projektnamen, Dateipfade oder Schlüssel.
- **Was ist neu.** Das Update-Fenster zeigt die Änderungen jeder Version in einfachen Worten.
- **Hardware-Kodierung auf mehr Rechnern.** Neben den Encodern von NVIDIA, Intel und AMD nutzt Cutline jetzt auch den in Windows eingebauten, sodass ältere Grafikkarten wieder in Hardware kodieren. Einstellungen → Leistung → „Hardware-Kodierung" legt den Weg fest: automatisch, einer der gefundenen Encoder oder Software.

**Verbessert**
- Öffnen, Speichern und automatisches Speichern großer Projekte laufen im Hintergrund – kein eingefrorenes Fenster mehr. Beim Verlassen eines Projekts wird gewartet, bis es wirklich gespeichert ist.
- Die Zeitleiste zeichnet bei hunderten Clips um ein Vielfaches schneller; Clips gleiten an ihren neuen Platz, Zoom und Rollen laufen weich.
- Die Namen von Text- und Effektspuren stehen in derselben Spalte wie die übrigen.
- Medien-Kacheln zeigen zuerst ihr Bild, der Streifen zum Durchblättern folgt.
- Epidemic Sound: Geladene Titel bleiben vorrätig und werden in anderen Projekten wiederverwendet; klarere Meldungen bei abgelaufener Anmeldung und erreichtem Limit.
- Whisper-Untertitel funktionieren auch, wenn der Benutzerordner einen Apostroph enthält.
- Einmaliger Hinweis, wenn die Hardware-Kodierung nur wegen eines veralteten Grafiktreibers nicht verfügbar ist.
- Untertitel: Die Spracherkennung ist wählbar (automatisch, Parakeet oder Whisper).
- Zahlen folgen der Sprache: Dezimalkomma im Deutschen, auch beim Eintippen von Werten.
- Whisper-Untertitel funktionieren unter Windows ohne Zutun – das mitgelieferte FFmpeg bringt jetzt alles Nötige mit.
- Linux: läuft mit dem FFmpeg 7 aktueller Distributionen; ist das installierte FFmpeg zu alt, kommt beim Start ein Hinweis.

**Behoben**
- Nach dem Import eines großen CapCut-Projekts konnte der Ton stumm sein.
- Diashows mit mehr als 150 Fotos und Übergängen lassen sich exportieren.
- „Zoom-Puls" lief in Projekten mit 60 Bildern/s halb so schnell.
- Linux: Vorschaubilder der Übergänge blieben leer, das letzte Bild eines Clips blieb nicht stehen, und Shader-Übergänge fielen im Export auf einen einfachen zurück.
- Proxys von Dateien, deren Bild später beginnt als der Ton, lagen um einige Bilder daneben.
- Ein Export-Bereich, der mitten in einem Effekt-Clip beginnt, springt nicht mehr.
- Sprachaufnahmen verlieren keinen Ton mehr, wenn die Platte kurz beschäftigt ist.
- „Neues Token erzeugen" schaltet MCP nicht mehr ab.
- Tab und Pfeiltasten funktionieren wieder auf Knöpfen und Reglern; die Leertaste startet weiterhin die Wiedergabe.
- Mehrere seltene Fälle, in denen Änderungen oder Dateien verloren gehen konnten (volle Platte, abgezogenes Laufwerk, zwei Aktionen gleichzeitig).

## 0.11.1 – 2026-11-15

### English

**New**
- **Hide content packs.** Under Settings → Content, the eye button hides a pack from all tabs while keeping it active – projects that use it keep working. Also works for the built-in essentials.
- **Sound effects as compact tiles.** More sounds per page, each with a small waveform. Click to listen; the waveform fills as it plays. Waveforms are there instantly.
- **Audio preview in the Media tab.** Audio files show their waveform and play on click.
- **Your own order.** Rearrange favourites and your own folders with the pencil button. In built-in folders, right-click → "Pin to top".
- **Save media as element or sound.** Right-click an image, GIF or audio file in the Media tab and save it to a folder of the Elements or Sounds tab – or create a new folder right there.
- **Paste goes where you expect.** Pasting lands in the track of the copied clip, or in the track you clicked afterwards, at the playhead. Later clips in that track move to make room.
- **Chapters are optional.** Chapter export is off by default (Settings → Projects → Export). The hint about chapters shorter than 10 s can be dismissed.

**Improved**
- The preview now shows transitions the way the export does – also after masked, zoomed or effect-heavy clips – and plays through them more smoothly.
- Text templates are readable in the light theme.
- A double-click inserts only once. Undo also removes a track that was created together with a clip. Esc leaves the reorder mode.
- Many loud sounds at once no longer clip in the exported file.

**Fixed**
- The project name in the Project panel can be edited again.
- "Add to library" now accepts every format the import supports (e.g. OGV, MTS, WMV).
- Several cut-off names and small display glitches.

### Deutsch

**Neu**
- **Pakete ausblenden.** Unter Einstellungen → Inhalte blendet das Auge ein Paket aus allen Tabs aus, es bleibt aber aktiv – Projekte, die es nutzen, funktionieren weiter. Geht auch für die Grundausstattung.
- **Soundeffekte als kompakte Kacheln.** Mehr Sounds auf einer Seite, jede Kachel mit kleiner Wellenform. Klick zum Anhören; die Wellenform füllt sich beim Abspielen. Die Wellenformen sind sofort da.
- **Audiovorschau im Medien-Tab.** Ton-Dateien zeigen ihre Wellenform und spielen per Klick.
- **Eigene Reihenfolge.** Favoriten und eigene Ordner lassen sich über den Stift umsortieren. In vorhandenen Ordnern: Rechtsklick → „Oben anpinnen“.
- **Medien als Element oder Sound speichern.** Rechtsklick auf ein Bild, GIF oder eine Ton-Datei im Medien-Tab speichert sie in einen Ordner des Elemente- oder Sounds-Tabs – auf Wunsch gleich in einen neuen.
- **Einfügen landet, wo man es erwartet.** Eingefügt wird in der Spur des kopierten Clips bzw. in der danach angeklickten Spur, an der Playhead-Position. Spätere Clips dieser Spur rücken zur Seite.
- **Kapitel nur auf Wunsch.** Der Kapitel-Export ist standardmäßig aus (Einstellungen → Projekte → Exportieren). Der Hinweis zu Kapiteln unter 10 s lässt sich wegklicken.

**Verbessert**
- Die Vorschau zeigt Übergänge wie der Export – auch nach maskierten, gezoomten oder effektlastigen Clips – und läuft dabei flüssiger.
- Textvorlagen sind im hellen Design lesbar.
- Ein Doppelklick fügt nur noch einmal ein. Rückgängig entfernt auch eine Spur, die zusammen mit einem Clip entstanden ist. Esc beendet den Bearbeiten-Modus.
- Viele laute Sounds gleichzeitig übersteuern in der exportierten Datei nicht mehr.

**Behoben**
- Der Projektname im Projekt-Panel lässt sich wieder ändern.
- „Zur Bibliothek hinzufügen“ nimmt jetzt jedes Format, das der Import kennt (z. B. OGV, MTS, WMV).
- Mehrere abgeschnittene Namen und kleine Darstellungsfehler.

## 0.11.0 – 2026-11-15

### English

**New**
- **Content packs.** One catalog for all effects, filters, transitions, sounds and elements. Switch packs on and off under Settings → Content, with sources and licenses for everything.
- **Elements tab.** The Stickers tab is now called Elements, with new folders such as calls to action, reactions, speech bubbles, frames, shapes and particles – plus 34 animated elements and 138 emoji.
- **Shader transitions.** 31 new transitions rendered on the graphics card. They look the same in the preview and in the exported video.
- **More effects, filters and sounds.** 19 new effects, 15 colour looks and 85 new sound effects.
- **Text animations.** 16 new in and out animations, 9 combined animations, 8 caption styles, 17 text templates and 8 fonts.
- **Animated images.** GIF and APNG files play as image clips – in the preview and in the export.

**Improved**
- The preview shows built-in transitions exactly like the export.
- Playback starts smoothly: pressing play no longer freezes the window for a moment.
- Cutline uses less processor time and memory while you hover, scrub and switch projects.
- Settings can be reset per section, and plugins now live in the settings.
- A visible focus frame when you use the keyboard.

**Fixed**
- Exports of very short projects, empty ranges and unusual values in project files no longer fail.
- Subtitle import reads more VTT files (without hours, with cue settings, Latin-1).
- A damaged video no longer stalls the creation of preview files.
- Many cut-off names, missing translations and small display glitches.

### Deutsch

**Neu**
- **Inhaltspakete.** Ein Katalog für alle Effekte, Filter, Übergänge, Sounds und Elemente. Pakete schaltest du unter Einstellungen → Inhalte ein und aus – mit Quellen und Lizenzen zu allem.
- **Elemente-Tab.** Der Sticker-Tab heißt jetzt Elemente, mit neuen Ordnern wie Aufrufe, Reaktionen, Sprechblasen, Rahmen, Formen und Partikel – dazu 34 bewegte Elemente und 138 Emoji.
- **Shader-Übergänge.** 31 neue Übergänge, berechnet auf der Grafikkarte. Sie sehen in der Vorschau genauso aus wie im fertigen Video.
- **Mehr Effekte, Filter und Sounds.** 19 neue Effekte, 15 Farblooks und 85 neue Soundeffekte.
- **Text-Animationen.** 16 neue Ein- und Ausblendungen, 9 Kombi-Animationen, 8 Untertitel-Stile, 17 Textvorlagen und 8 Schriften.
- **Bewegte Bilder.** GIF- und APNG-Dateien laufen als Bild-Clip – in der Vorschau und im Export.

**Verbessert**
- Die Vorschau zeigt eingebaute Übergänge genau wie der Export.
- Die Wiedergabe startet flüssig: Abspielen hält das Fenster nicht mehr kurz an.
- Cutline braucht weniger Rechenzeit und Speicher beim Zeigen, Scrubben und Projektwechsel.
- Einstellungen lassen sich je Bereich zurücksetzen, Plugins stehen jetzt in den Einstellungen.
- Ein sichtbarer Fokusrahmen bei Bedienung mit der Tastatur.

**Behoben**
- Exporte sehr kurzer Projekte, leerer Bereiche und ungewöhnlicher Werte in Projektdateien schlagen nicht mehr fehl.
- Der Untertitel-Import liest mehr VTT-Dateien (ohne Stunden, mit Cue-Einstellungen, Latin-1).
- Ein beschädigtes Video hält das Erzeugen der Vorschaudateien nicht mehr an.
- Viele abgeschnittene Namen, fehlende Übersetzungen und kleine Darstellungsfehler.

## 0.10.0 – 2026-11-15

### English

**New**
- **Arrange your workspace.** Swap the panels, put the timeline on top, place the media icon bar at the side or on top – and lock the layout.
- **Live preview while exporting.** The export dialog shows the frame being rendered.

**Improved**
- Hint texts and status colours are readable in all four themes.
- All dialogs look and behave the same; Esc closes every one of them.
- Tooltips show your own key bindings, and undo steps have names.

### Deutsch

**Neu**
- **Arbeitsfläche anordnen.** Bereiche tauschen, Zeitleiste nach oben, Medien-Symbolleiste seitlich oder oben – und das Layout sperren.
- **Live-Vorschau beim Export.** Der Export-Dialog zeigt das gerade berechnete Bild.

**Verbessert**
- Hinweistexte und Statusfarben sind in allen vier Designs lesbar.
- Alle Dialoge sehen gleich aus und verhalten sich gleich; Esc schließt jeden.
- Tooltips zeigen deine eigenen Tastenkürzel, Rückgängig-Schritte haben Namen.

## 0.9.1 – 2026-11-14

### English

**Improved**
- AV1 export works with the FFmpeg that comes with Cutline.

**Fixed**
- Export: AV1 bitrate, side files with an In/Out range, loudness of very loud audio and speeds down to 0.01×. Enter no longer skips the overwrite question.
- Shorts and templates keep overlays as overlays; Quick Actions handle reversed clips and speed curves.

### Deutsch

**Verbessert**
- AV1-Export klappt mit dem FFmpeg, das Cutline mitbringt.

**Behoben**
- Export: AV1-Bitrate, Begleitdateien mit In/Out-Bereich, Lautheit bei sehr lautem Ton und Tempo bis 0,01×. Enter überspringt die Überschreiben-Frage nicht mehr.
- Shorts und Vorlagen lassen Overlays Overlays bleiben; Quick Actions können rückwärts laufende Clips und Tempo-Kurven.

## 0.9.0 – 2026-11-14

### English

**New**
- **Move everything.** Ripple edits can move all tracks and markers together.
- **Quick Actions** with their own settings and a list of results.
- **Highlights to Shorts.** Turn highlights into Shorts; clips are refitted when the format changes, with a safe area in the player.
- **Ready for YouTube.** Loudness to −14 LUFS, YouTube bitrates, chapters and VTT captions on export.
- **Templates in open projects** and multicam audio from one main source.

### Deutsch

**Neu**
- **Alles mitziehen.** Ripple-Schnitte verschieben auf Wunsch alle Spuren und Marker mit.
- **Quick Actions** mit eigenen Einstellungen und einer Trefferliste.
- **Highlights als Shorts.** Highlights werden zu Shorts; Clips werden beim Formatwechsel neu eingepasst, mit Safe-Area im Player.
- **Bereit für YouTube.** Lautheit auf −14 LUFS, YouTube-Bitraten, Kapitel und VTT-Untertitel beim Export.
- **Vorlagen ins offene Projekt** einfügen und Multicam-Ton von einer Hauptquelle.
