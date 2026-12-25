; Every text of the installer that is ours, in English and Romanian.

!macro Text name en ro
  LangString ${name} ${LANG_ENGLISH} "${en}"
  LangString ${name} ${LANG_ROMANIAN} "${ro}"
!macroend

!insertmacro Text FolderTitle "Install ${PRODUCT} ${VERSION}" "Instalează ${PRODUCT} ${VERSION}"
!insertmacro Text FolderNote "For your account only, without administrator rights." "Doar pentru contul tău, fără drepturi de administrator."
!insertmacro Text FolderText "The folder below is fine for most people. Settings from an earlier version are kept." "Folderul de mai jos e bun pentru aproape oricine. Setările dintr-o versiune mai veche se păstrează."
!insertmacro Text DoneTitle "${PRODUCT} is installed" "${PRODUCT} e instalat"
!insertmacro Text DoneText "You find it in the Start menu. It tells you when a new version is out." "Îl găsești în meniul Start. Te anunță când apare o versiune nouă."
!insertmacro Text DoneRun "Open ${PRODUCT}" "Deschide ${PRODUCT}"
!insertmacro Text DoneDesktop "Put a shortcut on the desktop" "Pune o scurtătură pe desktop"

!insertmacro Text AppRuns "${PRODUCT} is running. It will be closed to continue." "${PRODUCT} rulează. Va fi închis ca să se poată continua."
!insertmacro Text AppStays "${PRODUCT} does not close. Right click its icon next to the clock, choose Quit, then try again." "${PRODUCT} nu se închide. Dă clic dreapta pe iconița de lângă ceas, alege Ieși, apoi încearcă din nou."
!insertmacro Text OldStays "The previous version could not be removed. Close it and try again. If you cancel, it stays as it is." "Versiunea veche nu a putut fi scoasă. Închide-o și încearcă din nou. Dacă anulezi, rămâne cum e."
!insertmacro Text OldForEveryone "An older ${PRODUCT} is installed for all users of this computer. Windows will ask for permission to remove it. Your settings are kept.$\r$\n$\r$\nIf you cancel, both versions stay." "O versiune mai veche de ${PRODUCT} e instalată pentru toți utilizatorii acestui calculator. Windows îți va cere permisiunea să o scoată. Setările tale se păstrează.$\r$\n$\r$\nDacă anulezi, rămân ambele versiuni."
!insertmacro Text CannotWrite "The files could not be written. Check the free space and that the folder is yours, then try again." "Fișierele nu au putut fi scrise. Verifică spațiul liber și dacă ai acces la folder, apoi încearcă din nou."
!insertmacro Text OldWindows "${PRODUCT} needs 64-bit Windows 10 (version 1809) or newer." "${PRODUCT} are nevoie de Windows 10 pe 64 de biți (versiunea 1809) sau mai nou."
!insertmacro Text WrongProcessor "This installer is for ARM computers. Download the x64 one." "Acest instalator e pentru calculatoare ARM. Descarcă varianta x64."

!insertmacro Text RemoveTitle "Uninstall ${PRODUCT}" "Dezinstalează ${PRODUCT}"
!insertmacro Text RemoveNote "The app and its shortcuts are removed." "Se scot aplicația și scurtăturile ei."
!insertmacro Text RemoveText "Public DNS and performance mode are Windows settings and stay as they are. To undo them, cancel, open the app and choose Automatic DNS and Original settings first." "DNS-ul public și modul performanță sunt setări Windows și rămân cum sunt. Ca să le anulezi, renunță acum, deschide aplicația și alege întâi DNS automat și Setări inițiale."
!insertmacro Text RemoveDataText "Also delete my settings, router password and history" "Șterge și setările, parola routerului și istoricul"
!insertmacro Text RemoveDataNote "Leave this off if you plan to install it again." "Lasă nebifat dacă vrei să o instalezi din nou."
!insertmacro Text RemoveButton "Uninstall" "Dezinstalează"
!insertmacro Text CannotRemove "${PRODUCT} could not be removed, because another program keeps it open." "${PRODUCT} nu a putut fi scos, pentru că alt program îl ține deschis."
