Unicode true
Name "CrateZip static reader fixture"
OutFile "${OUTPUT}"
SetDateSave off
!ifdef SOLID
SetCompressor /SOLID lzma
!else
SetCompressor zlib
!endif
!ifdef NOCRC
CRCCheck off
!else
CRCCheck force
!endif
Section
  SetOutPath "$INSTDIR\folder"
  !ifdef COPYHEADER
  SetCompress force
  !else
  SetCompress auto
  !endif
  File /oname=compressed.txt "compressed.txt"
  !ifdef COPYHEADER
  SetCompress off
  !endif
  File /oname=stored.txt "stored.txt"
  !ifdef DUPLICATE
  File /oname=stored.txt "compressed.txt"
  !endif
SectionEnd
