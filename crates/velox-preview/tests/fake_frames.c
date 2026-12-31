/* A stand-in for the frame functions of the playback library. Built by
 * tests/cframes.rs; FAKE_VERSION and FAKE_NO_GRAB make broken variants. */
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>

#ifndef FAKE_VERSION
#define FAKE_VERSION 1
#endif

typedef struct {
    void *opaque;
    int64_t size;
    int64_t (*read)(void *opaque, int64_t offset, uint8_t *buffer, int64_t length);
    void (*expect)(void *opaque, int64_t offset, int64_t length);
    int (*cancelled)(void *opaque);
} velox_frames_source;

typedef struct {
    int32_t longest_side;
    int32_t hardware;
} velox_frames_options;

typedef struct {
    int64_t time_ms;
    int32_t width;
    int32_t height;
    int32_t stride;
    const uint8_t *bgra;
} velox_frames_picture;

typedef struct {
    velox_frames_source source;
    int32_t side;
    uint8_t pixels[16 * 72];
} velox_frames;

#define KEYFRAMES 5000

uint32_t velox_frames_version(void) { return FAKE_VERSION; }

int velox_frames_open(const velox_frames_source *source, const velox_frames_options *options,
                      velox_frames **out) {
    uint8_t head[16];
    if (source->cancelled(source->opaque)) return -1;
    if (source->read(source->opaque, 0, head, sizeof head) != (int64_t)sizeof head) return -2;
    velox_frames *frames = calloc(1, sizeof *frames);
    frames->source = *source;
    frames->side = options->longest_side;
    *out = frames;
    return 0;
}

int64_t velox_frames_duration_ms(velox_frames *frames) { return frames->source.size; }

size_t velox_frames_keyframes(velox_frames *frames, int64_t *ms, size_t capacity) {
    (void)frames;
    for (size_t i = 0; i < capacity && i < KEYFRAMES; i++) ms[i] = (int64_t)i * 1000;
    return KEYFRAMES;
}

#ifndef FAKE_NO_GRAB
/* A 16 by 16 picture with 8 bytes of padding per row. The "frame" at `ms` is
 * the 100000 bytes at offset ms. Time 999999 has no picture. */
int velox_frames_grab(velox_frames *frames, int64_t ms, int exact, velox_frames_picture *out) {
    static uint8_t data[100000];
    velox_frames_source *s = &frames->source;
    if (ms == 999999) return -4;
    if (s->cancelled(s->opaque)) return -1;
    if (s->expect) s->expect(s->opaque, ms, sizeof data);
    for (int64_t done = 0; done < (int64_t)sizeof data;) {
        int64_t n = s->read(s->opaque, ms + done, data + done, (int64_t)sizeof data - done);
        if (n <= 0) return s->cancelled(s->opaque) ? -1 : -2;
        done += n;
    }
    for (int y = 0; y < 16; y++)
        for (int x = 0; x < 72; x++) frames->pixels[y * 72 + x] = x < 64 ? data[y] : 0xEE;
    out->time_ms = exact ? ms : ms / 1000 * 1000;
    out->width = 16;
    out->height = 16;
    out->stride = 72;
    out->bgra = frames->pixels;
    return 0;
}
#endif

void velox_frames_close(velox_frames *frames) { free(frames); }
