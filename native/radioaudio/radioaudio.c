/*
 * radioaudio : implementation (voir radioaudio.h et README.md). Une seule unite de compilation : miniaudio y est inclus
 * en mode implementation, limite a la partie peripheriques (ni decodage, ni moteur, ni graphe de noeuds).
 *
 * Backends compiles : WASAPI sous Windows, Core Audio sous macOS (liaison directe aux frameworks, sans chargement a
 * l'execution : compatible avec la signature et la notarisation), PulseAudio puis ALSA sous Linux, et partout le backend
 * null (horloge logicielle de miniaudio, pour les tests sans carte son). Un contexte du systeme n'essaie jamais le
 * backend null en silence : s'il n'y a pas de pilote, l'ouverture echoue et le poste le dit.
 */
#define _CRT_SECURE_NO_WARNINGS  /* MSVC : strncpy et sscanf sont employes avec des tailles bornees */
#define MA_NO_DECODING
#define MA_NO_ENCODING
#define MA_NO_GENERATION
#define MA_NO_RESOURCE_MANAGER
#define MA_NO_NODE_GRAPH
#define MA_NO_ENGINE
#define MA_ENABLE_ONLY_SPECIFIC_BACKENDS
#define MA_ENABLE_NULL
#if defined(_WIN32)
    #define MA_ENABLE_WASAPI
#elif defined(__APPLE__)
    #define MA_ENABLE_COREAUDIO
    #define MA_NO_RUNTIME_LINKING
#else
    #define MA_ENABLE_PULSEAUDIO
    #define MA_ENABLE_ALSA
#endif
#define MINIAUDIO_IMPLEMENTATION
#include "miniaudio.h"

#include "radioaudio.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

struct ra_context
{
    ma_context ma;
    ma_mutex lock;      /* enumeration et ouverture (jamais pris par le thread audio) */
    int32_t flags;
};

struct ra_stream
{
    ma_device device;   /* en premier : l'adresse ne bouge plus apres ma_device_init */
    int32_t kind;
    uint32_t channels;
    ra_render_proc render;
    ra_capture_proc capture;
    void* user;
};

/* Backends essayes pour un contexte du systeme, dans l'ordre. */
static const ma_backend g_ra_system_backends[] =
{
#if defined(_WIN32)
    ma_backend_wasapi
#elif defined(__APPLE__)
    ma_backend_coreaudio
#else
    ma_backend_pulseaudio,
    ma_backend_alsa
#endif
};

/* ------------------------------------------------------------------ versions et erreurs */

RA_API int32_t ra_abi_version(void)
{
    return RA_ABI_VERSION;
}

RA_API const char* ra_miniaudio_version(void)
{
    return MA_VERSION_STRING;
}

RA_API const char* ra_result_description(int32_t result)
{
    return ma_result_description((ma_result)result);
}

/* ------------------------------------------------------------------ identifiants */

static void ra_copy_string(char* dst, size_t size, const char* src)
{
    if (size == 0) {
        return;
    }
    if (src == NULL) {
        dst[0] = '\0';
        return;
    }
    strncpy(dst, src, size - 1);
    dst[size - 1] = '\0';
}

static ma_result ra_id_to_string(ma_backend backend, const ma_device_id* id, char* out, size_t size)
{
    out[0] = '\0';
    switch (backend)
    {
#if defined(MA_HAS_WASAPI)
        case ma_backend_wasapi:
        {
            /* Identifiant de point de terminaison MMDevice (IMMDevice::GetId), UTF-16 -> UTF-8. */
            int written = WideCharToMultiByte(CP_UTF8, 0, (const WCHAR*)id->wasapi, -1, out, (int)size, NULL, NULL);
            if (written <= 0) {
                out[0] = '\0';
                return MA_ERROR;
            }
            return MA_SUCCESS;
        }
#endif
        case ma_backend_coreaudio:
            ra_copy_string(out, size, id->coreaudio);  /* UID du peripherique */
            return MA_SUCCESS;
        case ma_backend_pulseaudio:
            ra_copy_string(out, size, id->pulse);
            return MA_SUCCESS;
        case ma_backend_alsa:
            ra_copy_string(out, size, id->alsa);
            return MA_SUCCESS;
        case ma_backend_jack:
            snprintf(out, size, "jack:%d", id->jack);
            return MA_SUCCESS;
        case ma_backend_null:
            if (id->nullbackend == 0) {
                ra_copy_string(out, size, "null");
            } else {
                snprintf(out, size, "null:%d", id->nullbackend);
            }
            return MA_SUCCESS;
        default:
            return MA_NOT_IMPLEMENTED;
    }
}

static ma_result ra_id_from_string(ma_backend backend, const char* text, ma_device_id* id)
{
    MA_ZERO_OBJECT(id);
    switch (backend)
    {
#if defined(MA_HAS_WASAPI)
        case ma_backend_wasapi:
        {
            int written = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, text, -1, (WCHAR*)id->wasapi, (int)ma_countof(id->wasapi));
            return written > 0 ? MA_SUCCESS : MA_INVALID_ARGS;
        }
#endif
        case ma_backend_coreaudio:
            if (strlen(text) >= sizeof(id->coreaudio)) {
                return MA_INVALID_ARGS;
            }
            ra_copy_string(id->coreaudio, sizeof(id->coreaudio), text);
            return MA_SUCCESS;
        case ma_backend_pulseaudio:
            if (strlen(text) >= sizeof(id->pulse)) {
                return MA_INVALID_ARGS;
            }
            ra_copy_string(id->pulse, sizeof(id->pulse), text);
            return MA_SUCCESS;
        case ma_backend_alsa:
            if (strlen(text) >= sizeof(id->alsa)) {
                return MA_INVALID_ARGS;
            }
            ra_copy_string(id->alsa, sizeof(id->alsa), text);
            return MA_SUCCESS;
        case ma_backend_jack:
            return sscanf(text, "jack:%d", &id->jack) == 1 ? MA_SUCCESS : MA_INVALID_ARGS;
        case ma_backend_null:
            if (strcmp(text, "null") == 0) {
                id->nullbackend = 0;
                return MA_SUCCESS;
            }
            return sscanf(text, "null:%d", &id->nullbackend) == 1 ? MA_SUCCESS : MA_INVALID_ARGS;
        default:
            return MA_NOT_IMPLEMENTED;
    }
}

/* ------------------------------------------------------------------ format natif */

#if defined(MA_HAS_COREAUDIO) && defined(MA_APPLE_DESKTOP)
/* Frequence nominale du peripherique (celle de « Configuration audio et MIDI ») : c'est elle que Core Audio impose. */
static ma_uint32 ra_coreaudio_nominal_rate(ma_context* context, ma_device_type type, const ma_device_id* id)
{
    AudioObjectID object;
    AudioObjectPropertyAddress address;
    Float64 rate = 0;
    UInt32 size = sizeof(rate);
    OSStatus status;

    if (ma_find_AudioObjectID(context, type, id, &object) != MA_SUCCESS) {
        return 0;
    }

    address.mSelector = kAudioDevicePropertyNominalSampleRate;
    address.mScope    = kAudioObjectPropertyScopeGlobal;
    address.mElement  = AUDIO_OBJECT_PROPERTY_ELEMENT;
    status = ((ma_AudioObjectGetPropertyData_proc)context->coreaudio.AudioObjectGetPropertyData)(object, &address, 0, NULL, &size, &rate);
    if (status != noErr || rate <= 0) {
        return 0;
    }
    return (ma_uint32)(rate + 0.5);
}
#endif

/* Format de mixage partage : le premier format natif hors mode exclusif (WASAPI : GetMixFormat). */
static ma_result ra_native_format(ra_context* context, ma_device_type type, const ma_device_id* id, int32_t* channels, int32_t* sample_rate)
{
    ma_device_info info;
    ma_uint32 i;
    ma_uint32 chosen = (ma_uint32)-1;
    ma_result result;

    *channels = 0;
    *sample_rate = 0;
    MA_ZERO_OBJECT(&info);
    result = ma_context_get_device_info(&context->ma, type, id, &info);
    if (result != MA_SUCCESS) {
        return result;
    }

    for (i = 0; i < info.nativeDataFormatCount; i += 1) {
        if ((info.nativeDataFormats[i].flags & MA_DATA_FORMAT_FLAG_EXCLUSIVE_MODE) == 0) {
            chosen = i;
            break;
        }
    }
    if (chosen == (ma_uint32)-1 && info.nativeDataFormatCount > 0) {
        chosen = 0;
    }
    if (chosen != (ma_uint32)-1) {
        *channels = (int32_t)info.nativeDataFormats[chosen].channels;
        *sample_rate = (int32_t)info.nativeDataFormats[chosen].sampleRate;
    }

#if defined(MA_HAS_COREAUDIO) && defined(MA_APPLE_DESKTOP)
    if (context->ma.backend == ma_backend_coreaudio) {
        ma_uint32 nominal = ra_coreaudio_nominal_rate(&context->ma, type, id);
        if (nominal != 0) {
            *sample_rate = (int32_t)nominal;
        }
    }
#endif
    return MA_SUCCESS;
}

/* ------------------------------------------------------------------ contexte */

RA_API int32_t ra_context_create(int32_t flags, ra_context** out)
{
    ra_context* context;
    ma_context_config config;
    ma_result result;

    if (out == NULL) {
        return MA_INVALID_ARGS;
    }
    *out = NULL;

    context = (ra_context*)calloc(1, sizeof(*context));
    if (context == NULL) {
        return MA_OUT_OF_MEMORY;
    }
    context->flags = flags;

    config = ma_context_config_init();
    config.threadPriority = ma_thread_priority_highest;
    if ((flags & RA_CONTEXT_NULL_BACKEND) != 0) {
        ma_backend null_backend = ma_backend_null;
        result = ma_context_init(&null_backend, 1, &config, &context->ma);
    } else {
        result = ma_context_init(g_ra_system_backends, (ma_uint32)ma_countof(g_ra_system_backends), &config, &context->ma);
    }
    if (result != MA_SUCCESS) {
        free(context);
        return result;
    }

    result = ma_mutex_init(&context->lock);
    if (result != MA_SUCCESS) {
        ma_context_uninit(&context->ma);
        free(context);
        return result;
    }

    *out = context;
    return MA_SUCCESS;
}

RA_API void ra_context_destroy(ra_context* context)
{
    if (context == NULL) {
        return;
    }
    ma_context_uninit(&context->ma);
    ma_mutex_uninit(&context->lock);
    free(context);
}

RA_API int32_t ra_context_backend(ra_context* context)
{
    if (context == NULL) {
        return RA_BACKEND_OTHER;
    }
    switch (context->ma.backend)
    {
        case ma_backend_null:       return RA_BACKEND_NULL;
        case ma_backend_wasapi:     return RA_BACKEND_WASAPI;
        case ma_backend_coreaudio:  return RA_BACKEND_COREAUDIO;
        case ma_backend_pulseaudio: return RA_BACKEND_PULSEAUDIO;
        case ma_backend_alsa:       return RA_BACKEND_ALSA;
        case ma_backend_jack:       return RA_BACKEND_JACK;
        default:                    return RA_BACKEND_OTHER;
    }
}

RA_API const char* ra_context_backend_name(ra_context* context)
{
    return context == NULL ? "" : ma_get_backend_name(context->ma.backend);
}

/* ------------------------------------------------------------------ enumeration */

RA_API int32_t ra_enumerate(ra_context* context, int32_t kind, int32_t with_format, ra_device_info* out, int32_t capacity, int32_t* total)
{
    ma_device_info* playback = NULL;
    ma_device_info* capture = NULL;
    ma_uint32 playback_count = 0;
    ma_uint32 capture_count = 0;
    ma_device_info* devices;
    ma_uint32 count;
    ma_device_type type;
    ma_uint32 i;
    ma_result result;

    if (context == NULL || total == NULL || capacity < 0 || (capacity > 0 && out == NULL)) {
        return MA_INVALID_ARGS;
    }
    *total = 0;
    type = kind == RA_KIND_CAPTURE ? ma_device_type_capture : ma_device_type_playback;

    ma_mutex_lock(&context->lock);
    result = ma_context_get_devices(&context->ma, &playback, &playback_count, &capture, &capture_count);
    if (result != MA_SUCCESS) {
        ma_mutex_unlock(&context->lock);
        return result;
    }

    devices = type == ma_device_type_capture ? capture : playback;
    count = type == ma_device_type_capture ? capture_count : playback_count;
    *total = (int32_t)count;

    for (i = 0; i < count && (int32_t)i < capacity; i += 1) {
        ra_device_info* item = &out[i];
        memset(item, 0, sizeof(*item));
        ra_id_to_string(context->ma.backend, &devices[i].id, item->id, sizeof(item->id));
        ra_copy_string(item->name, sizeof(item->name), devices[i].name);
        item->is_default = devices[i].isDefault ? 1 : 0;
        if (with_format) {
            (void)ra_native_format(context, type, &devices[i].id, &item->channels, &item->sample_rate);  /* illisible : 0 = inconnu */
        }
    }
    ma_mutex_unlock(&context->lock);
    return MA_SUCCESS;
}

RA_API int32_t ra_mix_format(ra_context* context, int32_t kind, const char* device_id, int32_t* channels, int32_t* sample_rate)
{
    ma_device_id id;
    const ma_device_id* pid = NULL;
    ma_result result;

    if (context == NULL || channels == NULL || sample_rate == NULL) {
        return MA_INVALID_ARGS;
    }
    *channels = 0;
    *sample_rate = 0;
    if (device_id != NULL && device_id[0] != '\0') {
        result = ra_id_from_string(context->ma.backend, device_id, &id);
        if (result != MA_SUCCESS) {
            return result;
        }
        pid = &id;
    }

    ma_mutex_lock(&context->lock);
    result = ra_native_format(context, kind == RA_KIND_CAPTURE ? ma_device_type_capture : ma_device_type_playback, pid, channels, sample_rate);
    ma_mutex_unlock(&context->lock);
    return result;
}

/* ------------------------------------------------------------------ flux */

/* Thread audio du pilote : aucun appel systeme, aucune allocation, aucun verrou. */
static void ra_on_data(ma_device* device, void* output, const void* input, ma_uint32 frames)
{
    ra_stream* stream = (ra_stream*)device->pUserData;
    if (stream->kind == RA_KIND_PLAYBACK) {
        if (stream->render != NULL) {
            stream->render(stream->user, (float*)output, frames, stream->channels);
        } else {
            MA_ZERO_MEMORY(output, (size_t)frames * stream->channels * sizeof(float));
        }
    } else if (stream->capture != NULL && input != NULL) {
        stream->capture(stream->user, (const float*)input, frames, stream->channels);
    }
}

static int32_t ra_stream_open(ra_context* context, int32_t kind, const char* device_id, int32_t exclusive, int32_t sample_rate,
                              int32_t channels, int32_t period_ms, ra_render_proc render, ra_capture_proc capture, void* user, ra_stream** out)
{
    ra_stream* stream;
    ma_device_config config;
    ma_device_id id;
    const ma_device_id* pid = NULL;
    ma_result result;

    if (context == NULL || out == NULL || channels <= 0 || channels > MA_MAX_CHANNELS || sample_rate < 0 || period_ms <= 0) {
        return MA_INVALID_ARGS;
    }
    *out = NULL;
    if (exclusive && (context->flags & RA_CONTEXT_DENY_EXCLUSIVE) != 0) {
        return MA_SHARE_MODE_NOT_SUPPORTED;
    }
    if (device_id != NULL && device_id[0] != '\0') {
        result = ra_id_from_string(context->ma.backend, device_id, &id);
        if (result != MA_SUCCESS) {
            return result;
        }
        pid = &id;
    }

    stream = (ra_stream*)calloc(1, sizeof(*stream));
    if (stream == NULL) {
        return MA_OUT_OF_MEMORY;
    }
    stream->kind = kind;
    stream->channels = (uint32_t)channels;
    stream->render = render;
    stream->capture = capture;
    stream->user = user;

    config = ma_device_config_init(kind == RA_KIND_CAPTURE ? ma_device_type_capture : ma_device_type_playback);
    config.sampleRate = (ma_uint32)sample_rate;
    config.periodSizeInMilliseconds = (ma_uint32)period_ms;
    config.performanceProfile = ma_performance_profile_low_latency;
    config.dataCallback = ra_on_data;
    config.pUserData = stream;
    config.wasapi.usage = ma_wasapi_usage_pro_audio;            /* MMCSS « Pro Audio » sur le thread du pilote */
    config.coreaudio.allowNominalSampleRateChange = MA_FALSE;  /* jamais changer la frequence du systeme */
    if (kind == RA_KIND_CAPTURE) {
        config.capture.pDeviceID = pid;
        config.capture.format = ma_format_f32;
        config.capture.channels = (ma_uint32)channels;
        config.capture.shareMode = ma_share_mode_shared;
    } else {
        config.playback.pDeviceID = pid;
        config.playback.format = ma_format_f32;
        config.playback.channels = (ma_uint32)channels;
        /* Carte multivoie : les voies en plus restent muettes (pas de recopie de la stereo sur les autres sorties). */
        config.playback.channelMixMode = ma_channel_mix_mode_simple;
        config.playback.shareMode = exclusive ? ma_share_mode_exclusive : ma_share_mode_shared;
    }

    ma_mutex_lock(&context->lock);
    result = ma_device_init(&context->ma, &config, &stream->device);
    ma_mutex_unlock(&context->lock);
    if (result != MA_SUCCESS) {
        free(stream);
        return result;
    }

    *out = stream;
    return MA_SUCCESS;
}

RA_API int32_t ra_output_open(ra_context* context, const char* device_id, int32_t exclusive, int32_t sample_rate, int32_t channels,
                              int32_t period_ms, ra_render_proc render, void* user, ra_stream** out)
{
    return ra_stream_open(context, RA_KIND_PLAYBACK, device_id, exclusive, sample_rate, channels, period_ms, render, NULL, user, out);
}

RA_API int32_t ra_input_open(ra_context* context, const char* device_id, int32_t sample_rate, int32_t channels,
                             int32_t period_ms, ra_capture_proc capture, void* user, ra_stream** out)
{
    return ra_stream_open(context, RA_KIND_CAPTURE, device_id, 0, sample_rate, channels, period_ms, NULL, capture, user, out);
}

RA_API int32_t ra_stream_start(ra_stream* stream)
{
    return stream == NULL ? MA_INVALID_ARGS : ma_device_start(&stream->device);
}

RA_API int32_t ra_stream_stop(ra_stream* stream)
{
    return stream == NULL ? MA_INVALID_ARGS : ma_device_stop(&stream->device);
}

RA_API int32_t ra_stream_is_started(ra_stream* stream)
{
    return stream != NULL && ma_device_is_started(&stream->device) ? 1 : 0;
}

RA_API int32_t ra_stream_info_get(ra_stream* stream, ra_stream_info* out)
{
    const ma_device* device;

    if (stream == NULL || out == NULL) {
        return MA_INVALID_ARGS;
    }
    device = &stream->device;
    memset(out, 0, sizeof(*out));
    out->sample_rate = (int32_t)device->sampleRate;
    if (stream->kind == RA_KIND_CAPTURE) {
        out->channels = (int32_t)device->capture.channels;
        out->period_frames = (int32_t)device->capture.intermediaryBufferCap;
        out->device_sample_rate = (int32_t)device->capture.internalSampleRate;
        out->device_channels = (int32_t)device->capture.internalChannels;
        out->device_period_frames = (int32_t)device->capture.internalPeriodSizeInFrames;
        out->device_periods = (int32_t)device->capture.internalPeriods;
        out->exclusive = device->capture.shareMode == ma_share_mode_exclusive ? 1 : 0;
        ra_copy_string(out->device_name, sizeof(out->device_name), device->capture.name);
    } else {
        out->channels = (int32_t)device->playback.channels;
        out->period_frames = (int32_t)device->playback.intermediaryBufferCap;
        out->device_sample_rate = (int32_t)device->playback.internalSampleRate;
        out->device_channels = (int32_t)device->playback.internalChannels;
        out->device_period_frames = (int32_t)device->playback.internalPeriodSizeInFrames;
        out->device_periods = (int32_t)device->playback.internalPeriods;
        out->exclusive = device->playback.shareMode == ma_share_mode_exclusive ? 1 : 0;
        ra_copy_string(out->device_name, sizeof(out->device_name), device->playback.name);
    }
    return MA_SUCCESS;
}

RA_API void ra_stream_close(ra_stream* stream)
{
    if (stream == NULL) {
        return;
    }
    ma_device_uninit(&stream->device);  /* arrete le flux et attend la fin du thread du pilote */
    free(stream);
}
