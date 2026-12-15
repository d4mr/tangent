// First Light, for Tangent: four voices and a filter. All timing below is in quarter notes at 90 bpm.
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define S 48000
#define BEAT 32000
#define N (24 * BEAT)
#define PI 3.14159265358979323846
static float master[N][2], sendbus[N][2];
double sine(double t) {
  return sin(2 * PI * t);
}
double hz(double m) {
  return 440 * exp2((m - 69) / 12);
}
double sat(double x) {
  return x / (1 + .32 * fabs(x));
}
double env(double t, double a, double d) {
  return (1 - exp(-t / a)) * exp(-t / d);
}
double rand1() {
  return (double)rand() / RAND_MAX - .5;
}
typedef struct {
  double z1, z2;
} SV;
double pole(SV* s, double x, double g, double k) {
  double b = (s->z1 + g * (x - s->z2)) / (1 + g * (g + k));
  double l = s->z2 + g * b;
  s->z1 = 2 * b - s->z1;
  s->z2 = 2 * l - s->z2;
  return l;
}
void voice(double start,
           int key,
           double vol,
           double length,
           int mode,
           double pan,
           double shade) {
  double freq = hz(key), phase[5], speed[5];
  for (int i = 0; i < 5; i++) {
    phase[i] = rand1() + .5;
    speed[i] = freq * exp2((i - 2) * .0036) / S;
  }
  SV lp[2] = {0}, rounder[2] = {0};
  for (int n = 0; n < (length + 1.6) * S; n++) {
    int at = start * S + n;
    if (at >= N)
      break;
    double t = (double)n / S, drift = 1 + .0019 * sine(t * .53 + key * .082) +
                                      .0014 * sine(t * 2.4 + start) -
                                      .023 * exp(-40 * t);
    double open = env(t, .092, .265) * 2.17;
    double cutoff = 180 + shade * (965 + freq * .64) * open;
    double amp = env(t, .042, 1.34) * exp(-fmax(0, t - length) * 6.4);
    double damping = .54;
    if (mode == 1) {
      cutoff = 360 + shade * 480 * (1 + .44 * sine(t * .31));
      amp = env(t, .47, 5) * exp(-fmax(0, t - length) * 2.1);
      damping = 1.1;
    }
    if (mode == 2) {
      cutoff = 135 + shade * 310 * open;
      amp = env(t, .022, 1.9) * exp(-fmax(0, t - length) * 10);
      damping = 1.2;
    }
    if (mode == 3) {
      cutoff = 650 + shade * 1650 * open;
      amp = env(t, .029, .38) * exp(-fmax(0, t - length) * 8);
      damping = .76;
    }
    double g = tan(PI * cutoff / S);
    double x[2] = {0};
    for (int i = 0; i < 5; i++) {
      phase[i] += speed[i] * drift;
      phase[i] -= floor(phase[i]);
      double saw = (phase[i] * 2 - 1), tri = 1 - 2 * fabs(saw);
      double raw = .68 * saw + .32 * tri;
      if (mode == 2)
        raw = .52 * saw + .48 * sine(phase[2]);
      if (mode == 3)
        raw = .58 * sine(phase[i] + .073 * sine(phase[i] * 2) * exp(-5 * t)) +
              .42 * tri;
      x[0] += raw * (i % 2 ? .09 : .31);
      x[1] += raw * (i % 2 ? .425 : .09);
    }
    for (int c = 0; c < 2; c++) {
      double low = pole(&lp[c], x[c], g, damping);
      double y = pole(&rounder[c], sat(low * 1.8), g * 1.6, 1.25);
      double v = vol * y * amp * (1 + pan * (c ? 1 : -1));
      master[at][c] += v;
      sendbus[at][c] += v * (mode == 2 ? .02 : mode == 1 ? .41 : .32);
    }
  }
}

static const int harmony[][6] = {
    {39, 55, 58, 62, 65, 70},  // Ebmaj9
    {31, 53, 57, 58, 62, 69},  // Gm9
    {29, 53, 58, 60, 63, 67},  // F9sus
    {34, 53, 57, 62, 65, 72},  // Bbmaj9
};

static void play(double beat,
                 int note,
                 double gain,
                 double length,
                 int timbre,
                 double pan) {
  voice(beat * 2 / 3, note, gain, length * 2 / 3, timbre, pan, .82);
}

static void chord(double beat, int index, double gain, double length) {
  const int* m = harmony[index];
  for (int i = 1; i <= 4; ++i) {
    play(beat, m[i], gain, length, 1, .23 * (i - 2.5));
    play(beat + .018 * i, m[i], gain * .88, length * .55, 0, .12 * (i - 2.5));
  }
  play(beat, m[0], gain * 1.6, length * .8, 2, 0);
}

// The suspended chord narrows to a breath before the downbeat. Let the
// launch motif fall back through the ninth as the welcome comes into view.
static void arrival(void) {
  chord(0, 0, .076, 3.7);
  play(.08, 77, .143, .90, 3, -.16);
  play(1.5, 74, .101, .65, 3, .25);
  chord(3, 1, .118, 2.5);
  chord(5, 2, .158, 2.42);
  int rise[] = {58, 62, 65, 69, 70, 72, 75, 77, 79, 82};
  for (int i = 0; i < 10; ++i)
    play(3.5 + i * .5 - (i > 6 ? (i - 6) * .167 : 0), rise[i], .069 + .013 * i,
         .38, 3, i % 2 ? .39 : -.39);
  // Swell a detuned upper choir into the crest.
  for (int i = 0; i < 4; ++i)
    play(4, harmony[2][i + 1] + 12, .086, 4, 1, i % 2 ? .44 : -.44);
  for (int n = 4 * BEAT; n < 8 * BEAT; ++n) {
    double x = (n - 4. * BEAT) / (4 * BEAT);
    double swell = (.8 + 1.3 * x * x) * fmin(1, (1 - x) * 12);
    for (int c = 0; c < 2; c++)
      master[n][c] *= swell;
  }
  chord(8, 3, .212, 4.1);
  play(8, 46, .33, 2.6, 2, 0);
  play(8.03, 86, .21, 1, 3, .09);
  play(8.5, 82, .147, .54, 3, -.24);
  play(9, 77, .126, .69, 3, .24);
  play(10.5, 72, .112, .55, 3, -.19);
  chord(12, 0, .087, 3.6);
  play(12.75, 74, .103, .48, 3, .21);
  play(13.25, 70, .079, .51, 3, -.26);
  chord(16, 3, .061, 2.8);
  play(16.06, 65, .077, 1, 3, .08);
}

static void room(void) {
  int order[] = {3, 0, 1, 2};
  for (int b = 0; b < 4; ++b) {
    int key = order[b];
    chord(b * 4, key, .068, 3.75);
    for (int j = 1; j <= 3; ++j)
      play(b * 4 + j + (j == 2 ? .24 : 0), harmony[key][1 + j], .073, .36, 0,
           j % 2 ? .18 : -.18);
    if (b % 2) {
      play(b * 4 + .77, harmony[key][5], .069, .4, 3, -.3);
      play(b * 4 + 1.28, harmony[key][4], .055, .39, 3, .3);
    }
  }
}

int main(int argc, char** argv) {
  if (argc != 2)
    return 1;
  srand(47);
  int count = N, loop = 0;
  if (!strcmp(argv[1], "hero"))
    arrival();
  else if (!strcmp(argv[1], "loop")) {
    room();
    count = 16 * BEAT;
    loop = 1;
  } else if (!strcmp(argv[1], "handoff")) {
    chord(0, 3, .142, 2.46);
    play(.04, 74, .114, .56, 3, -.18);
    play(.36, 77, .108, .49, 3, .26);
    play(.72, 82, .125, .58, 3, 0);
    count = 7 * BEAT;
  } else if (!strcmp(argv[1], "sfx-theme")) {
    play(0, 82, .087, .12, 3, .07);
    count = BEAT;
  } else
    return 1;

  for (int n = 0; n < N; n++)
    for (int c = 0; c < 2; c++) {
      int lag = c ? 24000 : 16000;
      if (n > lag) {
        sendbus[n][c] += .44 * sendbus[n - lag][1 - c];
        master[n][c] += .64 * sendbus[n - lag][1 - c];
      }
    }
  for (int k = 0; k < 14; k++) {
    int delay = 1801 + rand() % 2900, c = k % 2;
    double z = 0;
    float buf[5000] = {0};
    for (int n = 0; n < N; n++) {
      int j = n % delay;
      z = z * .32 + .68 * buf[j];
      buf[j] = sendbus[n][c] + z * .699;
      master[n][c] += .154 * z;
    }
  }
  // Fold the complete echo and reverb tails across the loop boundary.
  for (int n = 0; n < count; n++)
    for (int c = 0; c < 2; c++) {
      double v = master[n][c];
      if (loop && n + count < N)
        v += master[n + count][c];
      if (!loop)
        v *= fmin(1., (count - n) / (double)BEAT);
      master[n][c] = .85 * tanh(v * 1.13);
    }
  return fwrite(master, sizeof(master[0]), count, stdout) == count ? 0 : 1;
}
