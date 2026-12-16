// libmpv owns the clock, decoding and audio. No native video window: GPUI uploads the software render target.
#include <mpv/client.h>
#include <mpv/render.h>
#include <stdlib.h>

typedef struct {
    mpv_handle *mpv;
    mpv_render_context *render;
} Player;

void smb_close(Player *p) {
    if (p->render) mpv_render_context_free(p->render);
    if (p->mpv) mpv_terminate_destroy(p->mpv);
    free(p);
}

int smb_open(Player **out, const char *path, int muted) {
    Player *p = calloc(1, sizeof(*p));
    if (!p) return MPV_ERROR_NOMEM;
    p->mpv = mpv_create();
    int rc = MPV_ERROR_UNINITIALIZED;
    if (!p->mpv) goto fail;
    const char *options[][2] = {
        {"vo", "libmpv"}, {"loop-file", "inf"}, {"mute", muted ? "yes" : "no"},
        {"config", "no"}, {"load-scripts", "no"}, {"ytdl", "no"}, {"sub-auto", "no"},
        {"audio-file-auto", "no"}, {"osd-level", "0"}, {"access-references", "no"},
    };
    for (size_t i = 0; i < sizeof(options)/sizeof(options[0]); ++i) {
        rc = mpv_set_option_string(p->mpv, options[i][0], options[i][1]);
        if (rc < 0) goto fail;
    }
    rc = mpv_initialize(p->mpv);
    if (rc < 0) goto fail;
    mpv_render_param params[] = {{MPV_RENDER_PARAM_API_TYPE, (void *)MPV_RENDER_API_TYPE_SW}, {0}};
    rc = mpv_render_context_create(&p->render, p->mpv, params);
    if (rc < 0) goto fail;
    const char *command[] = {"loadfile", path, NULL};
    rc = mpv_command(p->mpv, command);
    if (rc < 0) goto fail;
    *out = p;
    return 0;
fail:
    smb_close(p);
    return rc;
}

int smb_error(Player *p) {
    for (;;) {
        mpv_event *ev = mpv_wait_event(p->mpv, 0);
        if (ev->event_id == MPV_EVENT_NONE) return 0;
        if (ev->event_id == MPV_EVENT_END_FILE) {
            mpv_event_end_file *end = ev->data;
            if (end->reason == MPV_END_FILE_REASON_ERROR) return end->error;
        }
        if (ev->event_id == MPV_EVENT_FILE_LOADED) {
            int64_t track;
            if (mpv_get_property(p->mpv, "vid", MPV_FORMAT_INT64, &track) < 0) return MPV_ERROR_NOTHING_TO_PLAY;
        }
    }
}

double smb_number(Player *p, const char *name) {
    double n = 0;
    return mpv_get_property(p->mpv, name, MPV_FORMAT_DOUBLE, &n) < 0 ? 0 : n;
}

int smb_flag(Player *p, const char *name) {
    int value = 0;
    mpv_get_property(p->mpv, name, MPV_FORMAT_FLAG, &value);
    return value;
}

int smb_set_flag(Player *p, const char *name, int value) {
    return mpv_set_property(p->mpv, name, MPV_FORMAT_FLAG, &value);
}

int smb_seek(Player *p, double seconds) {
    return mpv_set_property(p->mpv, "time-pos", MPV_FORMAT_DOUBLE, &seconds);
}

int smb_ready(Player *p) {
    return (mpv_render_context_update(p->render) & MPV_RENDER_UPDATE_FRAME) != 0;
}

int smb_render(Player *p, int width, int height, void *pixels) {
    int size[] = {width, height};
    int block = 0;
    size_t stride = (size_t)width * 4;
    mpv_render_param params[] = {
        {MPV_RENDER_PARAM_SW_SIZE, size}, {MPV_RENDER_PARAM_SW_FORMAT, "bgr0"},
        {MPV_RENDER_PARAM_SW_STRIDE, &stride}, {MPV_RENDER_PARAM_SW_POINTER, pixels},
        {MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME, &block}, {0}
    };
    return mpv_render_context_render(p->render, params);
}
