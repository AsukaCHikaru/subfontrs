#include <cstdlib>
#include <cstring>
#include <string>

#include <woff2/decode.h>
#include <woff2/encode.h>

#include "hb-ot.h"
#include "hb-subset.h"

namespace {

uint8_t* copy_out(const char* data, size_t size, size_t* out_size) {
  uint8_t* out = static_cast<uint8_t*>(malloc(size));
  if (out) {
    memcpy(out, data, size);
    *out_size = size;
  }
  return out;
}

}  // namespace

// Only referenced by hb-style, which is compiled in (see hb-config.h) but never
// called. Its real definition lives outside the subset amalgamation.
extern "C" hb_bool_t hb_ot_layout_get_size_params(hb_face_t*, unsigned int*,
                                                  unsigned int*,
                                                  hb_ot_name_id_t*,
                                                  unsigned int*,
                                                  unsigned int*) {
  return false;
}

// All functions return a malloc'ed buffer, or null on failure.

extern "C" uint8_t* subfont_woff2_to_sfnt(const uint8_t* data, size_t size,
                                          size_t* out_size) {
  std::string sfnt(woff2::ComputeWOFF2FinalSize(data, size), 0);
  woff2::WOFF2StringOut out(&sfnt);
  if (!woff2::ConvertWOFF2ToTTF(data, size, &out)) return nullptr;
  return copy_out(sfnt.data(), out.Size(), out_size);
}

extern "C" uint8_t* subfont_subset_to_woff2(const uint8_t* sfnt, size_t size,
                                            const uint32_t* codepoints,
                                            size_t num_codepoints,
                                            size_t* out_size) {
  hb_blob_t* blob = hb_blob_create(reinterpret_cast<const char*>(sfnt), size,
                                   HB_MEMORY_MODE_READONLY, nullptr, nullptr);
  hb_face_t* face = hb_face_create(blob, 0);
  hb_blob_destroy(blob);

  hb_subset_input_t* input = hb_subset_input_create_or_fail();
  hb_face_t* subset = nullptr;
  if (input) {
    // Keep every layout feature
    hb_set_t* features =
        hb_subset_input_set(input, HB_SUBSET_SETS_LAYOUT_FEATURE_TAG);
    hb_set_clear(features);
    hb_set_invert(features);

    hb_set_t* unicodes = hb_subset_input_unicode_set(input);
    for (size_t i = 0; i < num_codepoints; i++) {
      hb_set_add(unicodes, codepoints[i]);
    }
    subset = hb_subset_or_fail(face, input);
    hb_subset_input_destroy(input);
  }
  hb_face_destroy(face);
  if (!subset) return nullptr;

  hb_blob_t* result = hb_face_reference_blob(subset);
  hb_face_destroy(subset);
  unsigned int length = 0;
  const uint8_t* ttf =
      reinterpret_cast<const uint8_t*>(hb_blob_get_data(result, &length));

  size_t woff2_size = woff2::MaxWOFF2CompressedSize(ttf, length);
  std::string woff2(woff2_size, 0);
  bool ok = length > 0 &&
            woff2::ConvertTTFToWOFF2(ttf, length,
                                     reinterpret_cast<uint8_t*>(&woff2[0]),
                                     &woff2_size, woff2::WOFF2Params());
  hb_blob_destroy(result);
  return ok ? copy_out(woff2.data(), woff2_size, out_size) : nullptr;
}

extern "C" void subfont_free(uint8_t* data) { free(data); }
