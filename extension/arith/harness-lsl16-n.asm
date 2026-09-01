#! mrasm
; in   FE/FF = 16 bit value, FC = N
; out  FE/FF = value shifted left by N

.ORG 0

;------------------------------------------------------------------------------
; harness
;------------------------------------------------------------------------------
HARNESS:
        LDSP    0xEF                    ;stack for CALL

        ; read
        LD      R0,INT16IN
        MOV     (R0+),(0xFE)
        MOV     (R0),(0xFF)

        ; call
        LD      R0,INT16IN
        LD      R1,(0xFC)               ;N
        LD      R2,INT16OUT
        CALL    LSL16_N

        ; write back
        LD      R0,INT16OUT
        MOV     (0xFE),(R0+)
        MOV     (0xFF),(R0)

        STOP

;------------------------------------------------------------------------------
; LSL16_N
;------------------------------------------------------------------------------
LSL16_N:
        MOV     (R2+),(R0+)             ;copy the input to the output first,
        MOV     (R2),(R0)               ;so that N = 0 pipes through the input
        DEC     R2                      ;revert R2 to the low byte addr.   
        DEC     R0                      ;revert R0 

WHILE:
        TST     R1
        JZS     WHILE_END

        PUSH    R1
        MOV     R1,R2                   ;destination for LSL16
        CALL    LSL16
        POP     R1

        MOV     R0,R2                   ;keep shifting what was shifted
        DEC     R1
        JMP     WHILE

WHILE_END:
        RET

;------------------------------------------------------------------------------
; LSL16
;------------------------------------------------------------------------------
LSL16:
        PUSH    R2

        MOV     R2,(R0+)                ;low byte
        LSL     R2                      ;bit 7 -> carry
        MOV     (R1+),R2

        MOV     R2,(R0)                 ;high byte
        ADC     R2,R2                   ;double plus carry, same as RLC
        MOV     (R1),R2

        POP     R2
        RET

;------------------------------------------------------------------------------
; variables
;------------------------------------------------------------------------------
INT16IN:
        .DB     0,0
INT16OUT:
        .DB     0,0
