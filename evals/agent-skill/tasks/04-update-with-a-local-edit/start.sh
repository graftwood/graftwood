gw clone "$WORK/copy" >/dev/null
printf 'Reviewed by me.\n' >>"$WORK/copy/docs/guide.md"
other_writer docs/guide.md $'# Guide\n\nStart here.\nUpdated upstream.\n' "Update the guide"
