// Same overrides as harfbuzzjs' config-override-subset.h: they decide what ends
// up in the subset (e.g. HB_NO_STYLE drops STAT names), so keep them in sync.
#undef HB_NO_CFF
#undef HB_NO_OT_FONT_CFF
#undef HB_NO_SUBSET_CFF
#undef HB_NO_SUBSET_LAYOUT
#undef HB_NO_VAR
#undef HB_NO_STYLE
#undef HB_NO_VERTICAL
// Ours: fonts are subset from several threads.
#undef HB_NO_MT
