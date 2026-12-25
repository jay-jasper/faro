#pragma once
#include <stdarg.h>
#include <stddef.h>
typedef struct FILE FILE;
#define stdin ((FILE *)1)
#define stdout ((FILE *)2)
#define stderr ((FILE *)3)
#define EOF (-1)
int fprintf(FILE *, const char *, ...);
int snprintf(char *, size_t, const char *, ...);
size_t fwrite(const void *, size_t, size_t, FILE *);
size_t fread(void *, size_t, size_t, FILE *);
int fflush(FILE *);
int fgetc(FILE *);
int ferror(FILE *);
void clearerr(FILE *);
FILE *fopen(const char *, const char *);
int fclose(FILE *);
int rename(const char *, const char *);
int remove(const char *);
