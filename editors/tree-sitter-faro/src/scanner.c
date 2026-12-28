/* What a regular expression cannot say about Faro: which ends of lines end a statement, as in
 * compiler/faroc/src/lexer.faro, and that comments nest. */
#include "tree_sitter/parser.h"

#include <string.h>

enum Token { NEWLINE, COMMENT_REST, ERROR_SENTINEL };

void *tree_sitter_faro_external_scanner_create(void) {
    return NULL;
}

void tree_sitter_faro_external_scanner_destroy(void *none) {
    (void)none;
}

unsigned tree_sitter_faro_external_scanner_serialize(void *none, char *to) {
    (void)none;
    (void)to;
    return 0;
}

void tree_sitter_faro_external_scanner_deserialize(void *none, const char *from, unsigned len) {
    (void)none;
    (void)from;
    (void)len;
}

static void next(TSLexer *lexer) {
    lexer->advance(lexer, false);
}

static bool is_space(int32_t c) {
    return c == ' ' || c == '\t' || c == '\r' || c == '\n';
}

static bool is_letter(int32_t c) {
    return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') || c == '_';
}

/* The rest of a comment after its opening. */
static bool skip_comment(TSLexer *lexer) {
    int depth = 1;
    while (depth > 0 && !lexer->eof(lexer)) {
        int32_t c = lexer->lookahead;
        next(lexer);
        if (c == '/' && lexer->lookahead == '*') {
            next(lexer);
            depth += 1;
        } else if (c == '*' && lexer->lookahead == '/') {
            next(lexer);
            depth -= 1;
        }
    }
    return depth == 0;
}

/* Whether a statement goes on with what stands here, after an end of a line. */
static bool goes_on(TSLexer *lexer) {
    while (true) {
        while (is_space(lexer->lookahead)) {
            next(lexer);
        }
        if (lexer->lookahead != '/') {
            break;
        }
        next(lexer);
        if (lexer->lookahead == '/') {
            while (lexer->lookahead != '\n' && !lexer->eof(lexer)) {
                next(lexer);
            }
        } else if (lexer->lookahead == '*') {
            next(lexer);
            (void)skip_comment(lexer);
        } else {
            return true;
        }
    }
    if (lexer->eof(lexer)) {
        return true;
    }
    int32_t c = lexer->lookahead;
    if (c < 128 && strchr("{.;+*%<>&|^", (int)c) != NULL) {
        return true;
    }
    if (c == '-' || c == '=' || c == '!') {
        next(lexer);
        int32_t after = lexer->lookahead;
        return c == '-' ? after == '>' : c == '=' ? after == '=' || after == '>' : after == '=';
    }
    char word[10];
    unsigned len = 0;
    while (is_letter(lexer->lookahead) && len < sizeof(word) - 1) {
        word[len] = (char)lexer->lookahead;
        len += 1;
        next(lexer);
    }
    word[len] = '\0';
    return strcmp(word, "else") == 0 || strcmp(word, "uses") == 0 || strcmp(word, "as") == 0 ||
        strcmp(word, "in") == 0 || strcmp(word, "contract") == 0;
}

bool tree_sitter_faro_external_scanner_scan(void *none, TSLexer *lexer, const bool *valid) {
    (void)none;
    if (valid[ERROR_SENTINEL]) {
        return false;
    }
    if (valid[COMMENT_REST]) {
        lexer->result_symbol = COMMENT_REST;
        return skip_comment(lexer);
    }
    if (!valid[NEWLINE]) {
        return false;
    }
    while (is_space(lexer->lookahead) && lexer->lookahead != '\n') {
        lexer->advance(lexer, true);
    }
    if (lexer->lookahead != '\n') {
        return false;
    }
    next(lexer);
    lexer->mark_end(lexer);
    lexer->result_symbol = NEWLINE;
    return !goes_on(lexer);
}
