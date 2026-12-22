/*
 * Test-only: gives the Rust tests UxPlay's FairPlay tables with their sizes.
 *
 * The tables are defined (not declared) in UxPlay's omg_hax.h, omg_hax.c,
 * modified_md5.c and fairplay_playfair.c, so their sizes are known only to a
 * translation unit that compiles those definitions. This file compiles a second
 * copy of each, with its globals renamed (prefix uxref_) so it cannot clash
 * with the copy the functions use, and reports address and sizeof by name.
 * sap_hash and playfair_decrypt keep their names: the copies call the real
 * ones.
 * Nothing in third_party/ is edited.
 */
#include <assert.h>
#include <math.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/* omg_hax.c and omg_hax.h */
#define xor_blocks uxref_xor_blocks
#define z_xor uxref_z_xor
#define x_xor uxref_x_xor
#define t_xor uxref_t_xor
#define table_index uxref_table_index
#define message_table_index uxref_message_table_index
#define print_block uxref_print_block
#define permute_block_1 uxref_permute_block_1
#define permute_table_2 uxref_permute_table_2
#define permute_block_2 uxref_permute_block_2
#define generate_key_schedule uxref_generate_key_schedule
#define cycle uxref_cycle
#define decrypt_sap uxref_decrypt_sap
#define decrypt_key uxref_decrypt_key
#define decryptMessage uxref_decryptMessage
#define swap_bytes uxref_swap_bytes
#define generate_session_key uxref_generate_session_key
#define modified_md5 uxref_modified_md5
#define sap_iv uxref_sap_iv
#define sap_key_material uxref_sap_key_material
#define index_mangle uxref_index_mangle
#define initial_session_key uxref_initial_session_key
#define static_source_1 uxref_static_source_1
#define static_source_2 uxref_static_source_2
#define default_sap uxref_default_sap
#define message_key uxref_message_key
#define message_iv uxref_message_iv
#define z_key uxref_z_key
#define x_key uxref_x_key
#define t_key uxref_t_key
#define table_s1 uxref_table_s1
#define table_s2 uxref_table_s2
#define table_s3 uxref_table_s3
#define table_s4 uxref_table_s4
#define table_s5 uxref_table_s5
#define table_s6 uxref_table_s6
#define table_s7 uxref_table_s7
#define table_s8 uxref_table_s8
#define table_s9 uxref_table_s9
#define table_s10 uxref_table_s10
#include "playfair/omg_hax.c"
#undef printf

/* modified_md5.c */
#define F uxref_F
#define G uxref_G
#define H uxref_H
#define I uxref_I
#define rol uxref_rol
#define swap uxref_swap
#define shift uxref_shift
#include "playfair/modified_md5.c"
#undef printf

/* fairplay_playfair.c */
#define fairplay_init uxref_fairplay_init
#define fairplay_setup uxref_fairplay_setup
#define fairplay_handshake uxref_fairplay_handshake
#define fairplay_decrypt uxref_fairplay_decrypt
#define fairplay_destroy uxref_fairplay_destroy
#define reply_message uxref_reply_message
#define fp_header uxref_fp_header
#include "fairplay_playfair.c"

/* name -> address, total size in bytes, size of one element */
#define T(n)                                \
    if (!strcmp(name, #n)) {                \
        *bytes = sizeof(n);                 \
        *elem = sizeof(*(n));               \
        return (const void *) (n);          \
    }

const void *uxref_table(const char *name, size_t *bytes, size_t *elem)
{
    T(message_key) T(message_iv) T(z_key) T(x_key) T(t_key)
    T(table_s1) T(table_s2) T(table_s3) T(table_s4)
    T(table_s5) T(table_s6) T(table_s7) T(table_s8) T(table_s9) T(table_s10)
    T(index_mangle) T(initial_session_key) T(static_source_1) T(static_source_2)
    T(default_sap) T(shift) T(reply_message) T(fp_header)
    *bytes = 0;
    *elem = 0;
    return NULL;
}
