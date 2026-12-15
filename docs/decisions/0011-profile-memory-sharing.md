# 0011 · Concessões entre perfis vinculadas à revisão da nota

**Estado** · Proposto para a Fase 1.

Uma concessão liga uma revisão específica a um destinatário autenticado,
com filiação, permissão e prazo explícitos. O SQLite atual pode guardar
essa ligação usando metadados e a mesma transação que ordena alterações
da nota. Revisões antigas continuam indisponíveis após substituição da
nota. Assim, uma edição futura exige nova confirmação de compartilhamento.

Uma lista de acesso que acompanhasse a chave ativa reduziria a quantidade
de concessões em uso, mas estenderia o consentimento a edições futuras.
Copiar a nota para cada destinatário preservaria a revisão compartilhada
e aumentaria a retenção de conteúdo privado em outros registros e backups.
O vínculo por revisão permite ler uma versão consentida enquanto ela
permanece vigente no perfil de origem. A recuperação gerenciada invalida
concessões restauradas para evitar que o backup restabeleça autorizações.

O primeiro incremento materializa armazenamento e testes de isolamento.
A exposição em API e Studio depende da integração de identidade por
filiação. A admissão de turnos locais exige escopo separado, idempotência
por destinatário e stream ligado à sessão. Esses turnos persistem
proveniência e estado. A busca semântica depende de contrato posterior
para escopo, retenção do índice e exclusão de representações derivadas.
[Contrato e casos de aceitação](../phase-1/profile-memory-sharing.md)
