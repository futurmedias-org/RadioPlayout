/*
 * radioaudio : bibliotheque native mince du poste d'antenne, au-dessus de miniaudio (voir README.md).
 *
 * Elle expose une API C etroite, appelee par P/Invoke depuis Radio.Client.NativeAudio (Native AOT) :
 * un contexte (backend du systeme, ou backend null de miniaudio pour les tests sans carte son), l'enumeration
 * des sorties et des entrees, l'ouverture d'un flux de sortie ou d'entree en float32 entrelace, start / stop /
 * close, et la lecture du format reellement negocie.
 *
 * Contrat du callback (thread audio du pilote) : la bibliotheque n'alloue rien, ne verrouille rien et ne fait
 * aucune E/S entre le pilote et le callback ; elle remplit de silence la sortie quand aucun callback n'est donne.
 * Le callback ne doit jamais appeler les fonctions de ce fichier.
 *
 * Codes de retour : 0 = succes ; negatif = code d'erreur de miniaudio (ma_result), decrit par ra_result_description.
 * Chaines : UTF-8, terminees par zero.
 */
#ifndef RADIOAUDIO_H
#define RADIOAUDIO_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#if defined(_WIN32)
    #define RA_API __declspec(dllexport)
#else
    #define RA_API __attribute__((visibility("default")))
#endif

/* Version de l'interface binaire : le code C# refuse une bibliotheque d'une autre version. */
#define RA_ABI_VERSION 1

/* Drapeaux de ra_context_create. */
#define RA_CONTEXT_NULL_BACKEND    1  /* backend null de miniaudio : horloge logicielle, aucun peripherique (tests) */
#define RA_CONTEXT_DENY_EXCLUSIVE  2  /* simulation pour les tests : toute ouverture en mode exclusif est refusee */

/* Sens d'un peripherique. */
#define RA_KIND_PLAYBACK 0
#define RA_KIND_CAPTURE  1

/* Backend reellement ouvert par le contexte. */
#define RA_BACKEND_OTHER      0
#define RA_BACKEND_NULL       1
#define RA_BACKEND_WASAPI     2
#define RA_BACKEND_COREAUDIO  3
#define RA_BACKEND_PULSEAUDIO 4
#define RA_BACKEND_ALSA       5
#define RA_BACKEND_JACK       6

#define RA_ID_MAX   512
#define RA_NAME_MAX 256

typedef struct ra_context ra_context;
typedef struct ra_stream  ra_stream;

/*
 * Un peripherique. Identifiant : WASAPI = identifiant de point de terminaison MMDevice (le meme que NAudio),
 * Core Audio = UID du peripherique, null = "null". Format natif = format de mixage partage (WASAPI : GetMixFormat ;
 * Core Audio : frequence nominale du peripherique) ; 0 = inconnu ou non demande.
 */
typedef struct ra_device_info
{
    char id[RA_ID_MAX];
    char name[RA_NAME_MAX];
    int32_t is_default;
    int32_t channels;
    int32_t sample_rate;
} ra_device_info;

/* Format d'un flux ouvert : cote client (ce que voit le callback) et cote peripherique (interne). */
typedef struct ra_stream_info
{
    int32_t sample_rate;          /* frequence livree au callback */
    int32_t channels;             /* canaux livres au callback */
    int32_t period_frames;        /* taille fixe des blocs du callback, en frames */
    int32_t device_sample_rate;   /* frequence du peripherique */
    int32_t device_channels;      /* canaux du peripherique */
    int32_t device_period_frames; /* periode du peripherique, en frames */
    int32_t device_periods;       /* nombre de periodes du tampon du peripherique */
    int32_t exclusive;            /* 1 = mode exclusif obtenu */
    char device_name[RA_NAME_MAX];
} ra_stream_info;

/* Rendu : remplir output (frames * channels echantillons float32 entrelaces), toujours en entier. */
typedef void (*ra_render_proc)(void* user, float* output, uint32_t frames, uint32_t channels);

/* Capture : input contient frames * channels echantillons float32 entrelaces, au format demande. */
typedef void (*ra_capture_proc)(void* user, const float* input, uint32_t frames, uint32_t channels);

RA_API int32_t     ra_abi_version(void);
RA_API const char* ra_miniaudio_version(void);
RA_API const char* ra_result_description(int32_t result);

/* Contexte : backend du systeme (WASAPI, Core Audio, PulseAudio ou ALSA), ou null selon flags. */
RA_API int32_t     ra_context_create(int32_t flags, ra_context** out);
RA_API void        ra_context_destroy(ra_context* context);
RA_API int32_t     ra_context_backend(ra_context* context);
RA_API const char* ra_context_backend_name(ra_context* context);

/*
 * Enumere les peripheriques d'un sens. Remplit au plus capacity elements de out et ecrit le nombre total dans total
 * (rappeler avec un tableau plus grand si total > capacity). with_format = 1 : lit aussi le format natif de chacun.
 */
RA_API int32_t ra_enumerate(ra_context* context, int32_t kind, int32_t with_format, ra_device_info* out, int32_t capacity, int32_t* total);

/*
 * Format de mixage partage d'un peripherique (device_id NULL ou vide = peripherique par defaut). Erreur si le peripherique
 * est absent (MA_NO_DEVICE...) ; 0 = format inconnu (backend null : tout format est accepte).
 */
RA_API int32_t ra_mix_format(ra_context* context, int32_t kind, const char* device_id, int32_t* channels, int32_t* sample_rate);

/*
 * Ouvre une sortie float32 entrelacee (sans la demarrer). device_id NULL ou vide = peripherique par defaut (suivi
 * quand le systeme en change) ; exclusive = 1 : mode exclusif (WASAPI), MA_SHARE_MODE_NOT_SUPPORTED s'il est refuse ;
 * sample_rate / channels = format livre au callback (miniaudio convertit vers le peripherique) ; period_ms = taille
 * des blocs du callback. render NULL = silence.
 */
RA_API int32_t ra_output_open(ra_context* context, const char* device_id, int32_t exclusive, int32_t sample_rate, int32_t channels,
                              int32_t period_ms, ra_render_proc render, void* user, ra_stream** out);

/* Ouvre une entree float32 entrelacee au format demande (miniaudio convertit canaux et frequence), en mode partage. */
RA_API int32_t ra_input_open(ra_context* context, const char* device_id, int32_t sample_rate, int32_t channels,
                             int32_t period_ms, ra_capture_proc capture, void* user, ra_stream** out);

RA_API int32_t ra_stream_start(ra_stream* stream);
RA_API int32_t ra_stream_stop(ra_stream* stream);
RA_API int32_t ra_stream_is_started(ra_stream* stream);
RA_API int32_t ra_stream_info_get(ra_stream* stream, ra_stream_info* out);
/* Arrete et ferme : au retour, plus aucun callback ne sera appele. */
RA_API void    ra_stream_close(ra_stream* stream);

#ifdef __cplusplus
}
#endif

#endif /* RADIOAUDIO_H */
