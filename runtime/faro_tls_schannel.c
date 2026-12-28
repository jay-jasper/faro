/* std/tls on Windows: Schannel. TLS 1.3 needs Windows 11 or Server 2022; older ones use 1.2. */
#define WIN32_LEAN_AND_MEAN 1
#define SECURITY_WIN32 1
#define UNICODE 1
#undef _WIN32_WINNT
#define _WIN32_WINNT 0x0A00
#include <windows.h>

#include <wincrypt.h>

#include <ncrypt.h>
#include <schannel.h>
#include <security.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef struct {
    CredHandle creds;
    CtxtHandle context;
    /* The credentials of a server's connection belong to its listener. */
    bool has_creds;
    bool has_context;
    bool uses_supplied;
    SecPkgContext_StreamSizes sizes;
    /* What came out of a record and did not fit. */
    uint8_t *plain;
    size_t plain_at;
    size_t plain_len;
    size_t plain_cap;
    wchar_t host[256];
    HCERTSTORE roots;
    /* For ALPN: a SEC_APPLICATION_PROTOCOLS. */
    uint8_t *protocols;
    size_t protocols_size;
} Engine;

typedef struct {
    CredHandle creds;
    bool has_creds;
    NCRYPT_KEY_HANDLE key;
    PCCERT_CONTEXT cert;
    /* Where the system looks for the certificates between this one and the authority, and those that
     * were put there for this listener. */
    HCERTSTORE between;
    PCCERT_CONTEXT added[16];
    size_t added_len;
} Listening;

#include "faro_tls_core.h"

/* SCH_CREDENTIALS and TLS_PARAMETERS, which older headers lack. */
typedef struct {
    DWORD alpn_len;
    void *alpn;
    DWORD disabled_protocols;
    DWORD disabled_crypto_len;
    void *disabled_crypto;
    DWORD flags;
} TlsParameters;

typedef struct {
    DWORD version;
    DWORD format;
    DWORD certs_len;
    PCCERT_CONTEXT *certs;
    HCERTSTORE root_store;
    DWORD mappers_len;
    void **mappers;
    DWORD lifespan;
    DWORD flags;
    DWORD parameters_len;
    TlsParameters *parameters;
} Credentials;

enum {
    /* SSL 2 and 3, TLS 1.0 and 1.1, for both sides. */
    OLD_PROTOCOLS = 0x3FC,
    ONLY_1_2 = 0xC00,
    STRONG = 0x00400000,
    ALERT_FATAL = 2,
    ALERT_BAD_CERT = 42,
    ENCODING = X509_ASN_ENCODING | PKCS_7_ASN_ENCODING
};

static bool engine_is_there(void) {
    return true;
}

static void explain(char *to, size_t cap, const char *what, DWORD err) {
    wchar_t wide[160];
    char text[320] = "";
    DWORD n = FormatMessageW(FORMAT_MESSAGE_FROM_SYSTEM | FORMAT_MESSAGE_IGNORE_INSERTS, NULL, err, 0u, wide, 160u, NULL);
    while (n > 0u && wide[n - 1u] <= L' ') {
        n -= 1u;
    }
    n = n == 0u ? 0u : (DWORD)WideCharToMultiByte(CP_UTF8, 0u, wide, (int)n, text, (int)sizeof(text) - 1, NULL, NULL);
    text[n] = '\0';
    if (n == 0u) {
        (void)snprintf(text, sizeof(text), "error 0x%08lX", (unsigned long)err);
    }
    (void)snprintf(to, cap, "%s: %s", what, text);
}

static SECURITY_STATUS get_creds(bool is_server, PCCERT_CONTEXT cert, CredHandle *creds) {
    TlsParameters parameters = { 0u, NULL, OLD_PROTOCOLS, 0u, NULL, 0u };
    Credentials now;
    SCHANNEL_CRED before;
    TimeStamp until;
    wchar_t name[] = UNISP_NAME_W;
    DWORD flags = STRONG | (is_server ? SCH_CRED_NO_SYSTEM_MAPPER | SCH_CRED_DISABLE_RECONNECTS : SCH_CRED_MANUAL_CRED_VALIDATION | SCH_CRED_NO_DEFAULT_CREDS);
    memset(&now, 0, sizeof(now));
    now.version = 5u;
    now.certs_len = cert == NULL ? 0u : 1u;
    now.certs = cert == NULL ? NULL : &cert;
    now.flags = flags;
    now.parameters_len = 1u;
    now.parameters = &parameters;
    unsigned long use = is_server ? SECPKG_CRED_INBOUND : SECPKG_CRED_OUTBOUND;
    SECURITY_STATUS got = AcquireCredentialsHandleW(NULL, name, use, NULL, &now, NULL, NULL, creds, &until);
    if (got == SEC_E_OK) {
        return got;
    }
    memset(&before, 0, sizeof(before));
    before.dwVersion = SCHANNEL_CRED_VERSION;
    before.cCreds = now.certs_len;
    before.paCred = now.certs;
    before.dwFlags = flags;
    before.grbitEnabledProtocols = ONLY_1_2;
    return AcquireCredentialsHandleW(NULL, name, use, NULL, &before, NULL, NULL, creds, &until);
}

static void set_protocols(Engine *e, const char *names, size_t len) {
    if (len == 0u) {
        return;
    }
    size_t head = offsetof(SEC_APPLICATION_PROTOCOL_LIST, ProtocolList);
    e->protocols_size = offsetof(SEC_APPLICATION_PROTOCOLS, ProtocolLists) + head + len;
    e->protocols = (uint8_t *)get_mem(e->protocols_size + sizeof(SEC_APPLICATION_PROTOCOLS));
    SEC_APPLICATION_PROTOCOLS *all = (SEC_APPLICATION_PROTOCOLS *)(void *)e->protocols;
    all->ProtocolListsSize = (unsigned long)(head + len);
    all->ProtocolLists[0].ProtoNegoExt = SecApplicationProtocolNegotiationExt_ALPN;
    all->ProtocolLists[0].ProtocolListSize = (unsigned short)len;
    memcpy(all->ProtocolLists[0].ProtocolList, names, len);
}

/* The next certificate, or NULL; `at` goes on behind it. */
static PCCERT_CONTEXT next_cert(FaroStr der, size_t *at) {
    const uint8_t *from = (const uint8_t *)der.data + *at;
    size_t len = der_len(from, der.len - *at);
    *at += len;
    return len == 0u ? NULL : CertCreateCertificateContext(ENCODING, from, (DWORD)len);
}

static bool engine_begin(Tls *t, FaroStr host, FaroStr roots, FaroStr protocols) {
    Engine *e = &t->engine;
    int n = host.len == 0u || host.len > 255u ? 0 : MultiByteToWideChar(CP_UTF8, 0u, host.data, (int)host.len, e->host, 255);
    if (n <= 0) {
        (void)snprintf(t->why, sizeof(t->why), "the name of the server is not valid");
        return false;
    }
    e->host[n] = L'\0';
    set_protocols(e, protocols.data, protocols.len);
    if (roots.len > 0u) {
        e->roots = CertOpenStore(CERT_STORE_PROV_MEMORY, 0u, 0u, CERT_STORE_CREATE_NEW_FLAG, NULL);
        for (size_t at = 0u; at < roots.len;) {
            PCCERT_CONTEXT cert = next_cert(roots, &at);
            if (cert == NULL) {
                (void)snprintf(t->why, sizeof(t->why), "a certificate to trust cannot be read");
                return false;
            }
            (void)CertAddCertificateContextToStore(e->roots, cert, CERT_STORE_ADD_ALWAYS, NULL);
            (void)CertFreeCertificateContext(cert);
        }
    }
    SECURITY_STATUS got = get_creds(false, NULL, &e->creds);
    if (got != SEC_E_OK) {
        explain(t->why, sizeof(t->why), "Windows gave no connection", (DWORD)got);
        return false;
    }
    e->has_creds = true;
    return true;
}

static bool engine_serve(Tls *t) {
    t->engine.creds = t->from->on.creds;
    set_protocols(&t->engine, t->from->protocols, t->from->protocols_len);
    return true;
}

static void add_out(Tls *t, SecBuffer *token) {
    if (token->pvBuffer != NULL) {
        if (token->cbBuffer > 0u) {
            memcpy(bytes_room(&t->out, token->cbBuffer), token->pvBuffer, token->cbBuffer);
            t->out.len += token->cbBuffer;
        }
        (void)FreeContextBuffer(token->pvBuffer);
    }
}

/* One step of the handshake with what is in `in`, unless `is_empty`. */
static SECURITY_STATUS step(Tls *t, bool is_empty) {
    Engine *e = &t->engine;
    bool is_server = t->from != NULL;
    SecBuffer in[3];
    SecBuffer out = { 0u, SECBUFFER_TOKEN, NULL };
    unsigned long in_len = 0u;
    memset(in, 0, sizeof(in));
    if (!is_empty) {
        in[0].BufferType = SECBUFFER_TOKEN;
        in[0].pvBuffer = t->in.data + t->in.at;
        in[0].cbBuffer = (unsigned long)(t->in.len - t->in.at);
        in[1].BufferType = SECBUFFER_EMPTY;
        in_len = 2u;
    }
    if (!e->has_context && e->protocols != NULL) {
        in[in_len].BufferType = SECBUFFER_APPLICATION_PROTOCOLS;
        in[in_len].pvBuffer = e->protocols;
        in[in_len].cbBuffer = (unsigned long)e->protocols_size;
        in_len += 1u;
    }
    SecBufferDesc in_desc = { SECBUFFER_VERSION, in_len, in };
    SecBufferDesc out_desc = { SECBUFFER_VERSION, 1u, &out };
    unsigned long got_flags = 0u;
    TimeStamp until;
    CtxtHandle *old = e->has_context ? &e->context : NULL;
    CtxtHandle *made = e->has_context ? NULL : &e->context;
    SECURITY_STATUS got;
    if (is_server) {
        unsigned long flags = ASC_REQ_SEQUENCE_DETECT | ASC_REQ_REPLAY_DETECT | ASC_REQ_CONFIDENTIALITY | ASC_REQ_EXTENDED_ERROR | ASC_REQ_ALLOCATE_MEMORY | ASC_REQ_STREAM;
        got = AcceptSecurityContext(&e->creds, old, in_len == 0u ? NULL : &in_desc, flags, 0u, made, &out_desc, &got_flags, &until);
    } else {
        unsigned long flags = ISC_REQ_SEQUENCE_DETECT | ISC_REQ_REPLAY_DETECT | ISC_REQ_CONFIDENTIALITY | ISC_REQ_EXTENDED_ERROR | ISC_REQ_ALLOCATE_MEMORY | ISC_REQ_STREAM;
        flags |= e->uses_supplied ? ISC_REQ_USE_SUPPLIED_CREDS : 0u;
        got = InitializeSecurityContextW(&e->creds, old, e->host, flags, 0u, 0u, in_len == 0u ? NULL : &in_desc, 0u, made, &out_desc, &got_flags, &until);
    }
    if (got == SEC_E_INCOMPLETE_MESSAGE) {
        return got;
    }
    if (got == SEC_E_OK || got == SEC_I_CONTINUE_NEEDED || got == SEC_I_INCOMPLETE_CREDENTIALS) {
        e->has_context = true;
    }
    add_out(t, &out);
    if (!is_empty && got != SEC_I_INCOMPLETE_CREDENTIALS) {
        t->in.at = in[1].BufferType == SECBUFFER_EXTRA ? t->in.len - in[1].cbBuffer : t->in.len;
    }
    return got;
}

/* Whether the certificate is for this address. The check of Windows only knows names. */
static bool is_for_address(PCCERT_CONTEXT cert, const uint8_t address[4]) {
    PCERT_EXTENSION names = CertFindExtension(szOID_SUBJECT_ALT_NAME2, cert->pCertInfo->cExtension, cert->pCertInfo->rgExtension);
    CERT_ALT_NAME_INFO *list = NULL;
    DWORD size = 0u;
    bool is_found = false;
    if (names == NULL || !CryptDecodeObjectEx(ENCODING, X509_ALTERNATE_NAME, names->Value.pbData, names->Value.cbData, CRYPT_DECODE_ALLOC_FLAG, NULL, &list, &size)) {
        return false;
    }
    for (DWORD i = 0u; i < list->cAltEntry; i += 1u) {
        const CERT_ALT_NAME_ENTRY *one = &list->rgAltEntry[i];
        is_found = is_found || (one->dwAltNameChoice == CERT_ALT_NAME_IP_ADDRESS && one->IPAddress.cbData == 4u && memcmp(one->IPAddress.pbData, address, 4u) == 0);
    }
    (void)LocalFree(list);
    return is_found;
}

static bool to_address(const wchar_t *host, uint8_t address[4]) {
    unsigned a = 0u;
    int parts = 0;
    bool has_digit = false;
    for (const wchar_t *at = host;; at += 1) {
        if (*at >= L'0' && *at <= L'9' && a < 26u) {
            a = a * 10u + (unsigned)(*at - L'0');
            has_digit = true;
        } else if ((*at == L'.' || *at == L'\0') && has_digit && a < 256u && parts < 4) {
            address[parts] = (uint8_t)a;
            parts += 1;
            a = 0u;
            has_digit = false;
            if (*at == L'\0') {
                return parts == 4;
            }
        } else {
            return false;
        }
    }
}

/* 0 if the certificate of the server is good. */
static DWORD check_cert(Engine *e) {
    PCCERT_CONTEXT cert = NULL;
    SECURITY_STATUS got = QueryContextAttributesW(&e->context, SECPKG_ATTR_REMOTE_CERT_CONTEXT, &cert);
    if (got != SEC_E_OK || cert == NULL) {
        return got == SEC_E_OK ? (DWORD)SEC_E_NO_CREDENTIALS : (DWORD)got;
    }
    char usage[] = szOID_PKIX_KP_SERVER_AUTH;
    char *usages[] = { usage };
    CERT_CHAIN_PARA para;
    PCCERT_CHAIN_CONTEXT chain = NULL;
    DWORD bad = 0u;
    memset(&para, 0, sizeof(para));
    para.cbSize = (DWORD)sizeof(para);
    para.RequestedUsage.dwType = USAGE_MATCH_TYPE_AND;
    para.RequestedUsage.Usage.cUsageIdentifier = 1u;
    para.RequestedUsage.Usage.rgpszUsageIdentifier = usages;
    /* What the server sent, and what the program trusts. */
    HCERTSTORE known = CertOpenStore(CERT_STORE_PROV_COLLECTION, 0u, 0u, 0u, NULL);
    (void)CertAddStoreToCollection(known, cert->hCertStore, 0u, 0u);
    if (e->roots != NULL) {
        (void)CertAddStoreToCollection(known, e->roots, 0u, 0u);
    }
    if (!CertGetCertificateChain(NULL, cert, NULL, known, &para, 0u, NULL, &chain)) {
        bad = GetLastError();
    } else {
        SSL_EXTRA_CERT_CHAIN_POLICY_PARA ssl;
        CERT_CHAIN_POLICY_PARA policy;
        CERT_CHAIN_POLICY_STATUS status;
        uint8_t address[4];
        bool is_address = to_address(e->host, address);
        memset(&ssl, 0, sizeof(ssl));
        memset(&policy, 0, sizeof(policy));
        memset(&status, 0, sizeof(status));
        ssl.cbSize = (DWORD)sizeof(ssl);
        ssl.dwAuthType = AUTHTYPE_SERVER;
        ssl.fdwChecks = is_address ? 0x1000u : 0u; /* SECURITY_FLAG_IGNORE_CERT_CN_INVALID */
        ssl.pwszServerName = e->host;
        policy.cbSize = (DWORD)sizeof(policy);
        policy.pvExtraPolicyPara = &ssl;
        status.cbSize = (DWORD)sizeof(status);
        const CERT_SIMPLE_CHAIN *simple = chain->cChain > 0u ? chain->rgpChain[0] : NULL;
        if (e->roots != NULL && simple != NULL && simple->cElement > 0u) {
            /* Windows does not know this authority, but the program does. */
            PCCERT_CONTEXT last = simple->rgpElement[simple->cElement - 1u]->pCertContext;
            PCCERT_CONTEXT same = CertFindCertificateInStore(e->roots, ENCODING, 0u, CERT_FIND_EXISTING, last, NULL);
            if (same != NULL) {
                policy.dwFlags = CERT_CHAIN_POLICY_ALLOW_UNKNOWN_CA_FLAG;
                (void)CertFreeCertificateContext(same);
            }
        }
        if (!CertVerifyCertificateChainPolicy(CERT_CHAIN_POLICY_SSL, chain, &policy, &status)) {
            bad = GetLastError();
        } else {
            bad = status.dwError;
        }
        if (bad == 0u && is_address && !is_for_address(cert, address)) {
            bad = (DWORD)CERT_E_CN_NO_MATCH;
        }
        CertFreeCertificateChain(chain);
    }
    (void)CertCloseStore(known, 0u);
    (void)CertFreeCertificateContext(cert);
    return bad;
}

/* Tells the peer something and makes the message for it. */
static void tell(Tls *t, void *what, size_t size) {
    SecBuffer one = { (unsigned long)size, SECBUFFER_TOKEN, what };
    SecBufferDesc desc = { SECBUFFER_VERSION, 1u, &one };
    if (t->engine.has_context && ApplyControlToken(&t->engine.context, &desc) == SEC_E_OK) {
        (void)step(t, true);
    }
}

static int engine_shake(Tls *t) {
    Engine *e = &t->engine;
    while (true) {
        bool is_first = !e->has_context && t->from == NULL;
        if (!is_first && t->in.at == t->in.len) {
            return 0;
        }
        SECURITY_STATUS got = step(t, is_first);
        if (got == SEC_E_INCOMPLETE_MESSAGE) {
            return 0;
        }
        if (got == SEC_I_INCOMPLETE_CREDENTIALS && !e->uses_supplied) {
            /* The server asks for a certificate; there is none. */
            e->uses_supplied = true;
            continue;
        }
        if (got == SEC_I_CONTINUE_NEEDED) {
            continue;
        }
        if (got == SEC_E_OK) {
            got = QueryContextAttributesW(&e->context, SECPKG_ATTR_STREAM_SIZES, &e->sizes);
        }
        if (got != SEC_E_OK) {
            explain(t->why, sizeof(t->why), "the handshake failed", (DWORD)got);
            return -1;
        }
        DWORD bad = t->from == NULL ? check_cert(e) : 0u;
        if (bad != 0u) {
            SCHANNEL_ALERT_TOKEN alert = { SCHANNEL_ALERT, ALERT_FATAL, ALERT_BAD_CERT };
            explain(t->why, sizeof(t->why), "the certificate is not good", bad);
            tell(t, &alert, sizeof(alert));
            return -1;
        }
        return 1;
    }
}

static void keep_plain(Engine *e, const void *data, size_t len) {
    if (e->plain_cap < len) {
        free(e->plain);
        e->plain = (uint8_t *)get_mem(len);
        e->plain_cap = len;
    }
    memcpy(e->plain, data, len);
    e->plain_at = 0u;
    e->plain_len = len;
}

static int64_t engine_take(Tls *t, char *buf, size_t len) {
    Engine *e = &t->engine;
    while (e->plain_at == e->plain_len) {
        if (t->in.at == t->in.len) {
            return -1;
        }
        SecBuffer parts[4];
        memset(parts, 0, sizeof(parts));
        parts[0].BufferType = SECBUFFER_DATA;
        parts[0].pvBuffer = t->in.data + t->in.at;
        parts[0].cbBuffer = (unsigned long)(t->in.len - t->in.at);
        SecBufferDesc desc = { SECBUFFER_VERSION, 4u, parts };
        SECURITY_STATUS got = DecryptMessage(&e->context, &desc, 0u, NULL);
        if (got == SEC_E_INCOMPLETE_MESSAGE) {
            return -1;
        }
        if (got == SEC_I_CONTEXT_EXPIRED) {
            return 0;
        }
        if (got != SEC_E_OK && got != SEC_I_RENEGOTIATE) {
            return -2;
        }
        size_t rest = 0u;
        for (int i = 0; i < 4; i += 1) {
            if (parts[i].BufferType == SECBUFFER_DATA && parts[i].cbBuffer > 0u) {
                keep_plain(e, parts[i].pvBuffer, parts[i].cbBuffer);
            } else if (parts[i].BufferType == SECBUFFER_EXTRA) {
                rest = parts[i].cbBuffer;
            }
        }
        t->in.at = t->in.len - rest;
        /* In TLS 1.3 this is a message about keys or tickets. A new handshake in TLS 1.2 is refused. */
        if (got == SEC_I_RENEGOTIATE && step(t, false) != SEC_E_OK) {
            return -2;
        }
    }
    size_t n = e->plain_len - e->plain_at < len ? e->plain_len - e->plain_at : len;
    memcpy(buf, e->plain + e->plain_at, n);
    e->plain_at += n;
    return (int64_t)n;
}

static bool engine_put(Tls *t, const char *buf, size_t len) {
    Engine *e = &t->engine;
    while (len > 0u) {
        size_t n = len < e->sizes.cbMaximumMessage ? len : e->sizes.cbMaximumMessage;
        uint8_t *to = bytes_room(&t->out, e->sizes.cbHeader + n + e->sizes.cbTrailer);
        memcpy(to + e->sizes.cbHeader, buf, n);
        SecBuffer parts[4] = {
            { e->sizes.cbHeader, SECBUFFER_STREAM_HEADER, to },
            { (unsigned long)n, SECBUFFER_DATA, to + e->sizes.cbHeader },
            { e->sizes.cbTrailer, SECBUFFER_STREAM_TRAILER, to + e->sizes.cbHeader + n },
            { 0u, SECBUFFER_EMPTY, NULL },
        };
        SecBufferDesc desc = { SECBUFFER_VERSION, 4u, parts };
        if (EncryptMessage(&e->context, 0u, &desc, 0u) != SEC_E_OK) {
            return false;
        }
        t->out.len += (size_t)parts[0].cbBuffer + parts[1].cbBuffer + parts[2].cbBuffer;
        buf += n;
        len -= n;
    }
    return true;
}

static void engine_bye(Tls *t) {
    DWORD what = SCHANNEL_SHUTDOWN;
    tell(t, &what, sizeof(what));
}

static void engine_free(Engine *e) {
    if (e->has_context) {
        (void)DeleteSecurityContext(&e->context);
    }
    if (e->has_creds) {
        (void)FreeCredentialsHandle(&e->creds);
    }
    if (e->roots != NULL) {
        (void)CertCloseStore(e->roots, 0u);
    }
    if (e->plain != NULL) {
        faro_secure_zero(e->plain, e->plain_cap);
    }
    free(e->plain);
    free(e->protocols);
}

/* ---- Listeners. */

/* The service of Windows that does the handshakes takes only keys that have a name. So the key is in
 * the store of this user until the listener closes. */
static bool store_key(Listener *l, FaroStr key) {
    static _Atomic int count;
    wchar_t name[64];
    wchar_t provider_name[] = MS_KEY_STORAGE_PROVIDER;
    NCRYPT_PROV_HANDLE provider = 0u;
    (void)swprintf(name, 64u, L"faro-tls-%lu-%d", (unsigned long)GetCurrentProcessId(), atomic_fetch_add(&count, 1));
    NCryptBuffer named = { (ULONG)((wcslen(name) + 1u) * sizeof(wchar_t)), NCRYPTBUFFER_PKCS_KEY_NAME, name };
    NCryptBufferDesc with = { NCRYPTBUFFER_VERSION, 1u, &named };
    SECURITY_STATUS got = NCryptOpenStorageProvider(&provider, provider_name, 0u);
    if (got == ERROR_SUCCESS) {
        got = NCryptImportKey(provider, 0u, NCRYPT_PKCS8_PRIVATE_KEY_BLOB, &with, &l->on.key, (PBYTE)(uintptr_t)key.data, (DWORD)key.len, NCRYPT_OVERWRITE_KEY_FLAG | NCRYPT_SILENT_FLAG);
        (void)NCryptFreeObject(provider);
    }
    if (got != ERROR_SUCCESS) {
        l->on.key = 0u;
        explain(last_error, sizeof(last_error), "the key cannot be used", (DWORD)got);
        return false;
    }
    DWORD size = 0u;
    bool is_same = false;
    if (CryptExportPublicKeyInfo(l->on.key, 0u, X509_ASN_ENCODING, NULL, &size)) {
        CERT_PUBLIC_KEY_INFO *open = (CERT_PUBLIC_KEY_INFO *)get_mem(size);
        is_same = CryptExportPublicKeyInfo(l->on.key, 0u, X509_ASN_ENCODING, open, &size) && CertComparePublicKeyInfo(X509_ASN_ENCODING, open, &l->on.cert->pCertInfo->SubjectPublicKeyInfo);
        free(open);
    }
    if (!is_same) {
        say("the key belongs to another certificate");
        return false;
    }
    CRYPT_KEY_PROV_INFO info;
    memset(&info, 0, sizeof(info));
    info.pwszContainerName = name;
    info.pwszProvName = provider_name;
    info.dwFlags = CRYPT_SILENT;
    if (!CertSetCertificateContextProperty(l->on.cert, CERT_KEY_PROV_INFO_PROP_ID, 0u, &info)) {
        explain(last_error, sizeof(last_error), "the key cannot be used", GetLastError());
        return false;
    }
    return true;
}

static bool listen_begin(Listener *l, FaroStr certs, FaroStr key) {
    size_t at = 0u;
    l->on.cert = next_cert(certs, &at);
    if (l->on.cert == NULL) {
        say("the certificate cannot be used");
        return false;
    }
    while (at < certs.len) {
        PCCERT_CONTEXT cert = next_cert(certs, &at);
        if (cert == NULL) {
            say("the certificate cannot be used");
            return false;
        }
        if (l->on.between == NULL) {
            l->on.between = CertOpenStore(CERT_STORE_PROV_SYSTEM_W, 0u, 0u, CERT_SYSTEM_STORE_CURRENT_USER, L"CA");
        }
        PCCERT_CONTEXT added = NULL;
        if (l->on.between != NULL && l->on.added_len < 16u && CertAddCertificateContextToStore(l->on.between, cert, CERT_STORE_ADD_NEW, &added)) {
            l->on.added[l->on.added_len] = added;
            l->on.added_len += 1u;
        }
        (void)CertFreeCertificateContext(cert);
    }
    if (!store_key(l, key)) {
        return false;
    }
    SECURITY_STATUS got = get_creds(true, l->on.cert, &l->on.creds);
    if (got != SEC_E_OK) {
        explain(last_error, sizeof(last_error), "the certificate cannot be used", (DWORD)got);
        return false;
    }
    l->on.has_creds = true;
    return true;
}

static void listen_free(Listening *on) {
    if (on->has_creds) {
        (void)FreeCredentialsHandle(&on->creds);
    }
    for (size_t i = 0u; i < on->added_len; i += 1u) {
        (void)CertDeleteCertificateFromStore(on->added[i]);
    }
    if (on->between != NULL) {
        (void)CertCloseStore(on->between, 0u);
    }
    if (on->cert != NULL) {
        (void)CertFreeCertificateContext(on->cert);
    }
    if (on->key != 0u) {
        (void)NCryptDeleteKey(on->key, NCRYPT_SILENT_FLAG);
    }
}
