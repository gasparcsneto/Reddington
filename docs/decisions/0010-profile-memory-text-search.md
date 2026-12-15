# 0010 · Busca textual sobre notas vigentes

**Estado** · Proposto para a Fase 1.

O perfil já tem um limite de 32 notas, cada uma com até 4.096 bytes.
O caminho inicial usa a chave primária SQLite `(profile, key)`, o filtro
de vigência da leitura atual e correspondência de substring por `instr`
com parâmetros vinculados. Retorna somente chave e carimbos de tempo.
A consulta tem ordenação por chave e cursor exclusivo. Cada página
possui seu próprio snapshot.

FTS5 oferece tokenização, índices textuais e ordenação por relevância.
Sua adoção exigiria sincronizar e limpar outro índice persistente que
pode conter material privado, além de refazer a especificação de
correspondência. A busca vetorial também precisa de definição de embeddings,
política de geração e retenção. O volume atual e a semântica literal
favorecem a consulta sobre o store existente. Reavaliar as alternativas
quando um limite maior, busca linguística ou semântica trouxer requisitos
medidos de latência e cobertura.

A API proposta envia o termo em POST. O serviço aplica autorização por
perfil e revalida o login sob a barreira de identidade antes de consultar.
O cliente recupera valores pelo GET existente após seleção explícita.
Notas de outros perfis, históricos e cópias ficam fora da busca.
[Contrato e critérios de aceitação](../phase-1/profile-memory-text-search.md)
