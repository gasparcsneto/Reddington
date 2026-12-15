# F1-SKILLS-STORE · Registro SQLite de skills

O esquema SQLite 8 guarda revisões imutáveis, publicações, concessões
por perfil e eventos. O rascunho recebe um número e o digest calculado
do manifesto canônico e do Markdown literal. O store valida o pacote
na entrada, registra o operador que o apresentou e grava o corpo
separado dos eventos.

Publicar exige a referência exata do rascunho corrente. Para conceder
ou revogar, o operador apresenta a geração do vínculo e o perfil
pertence à configuração de identidades do chamador. A decisão e seu
evento confirmam juntos. Revogar preserva a geração do vínculo.
Conceder de novo a mesma revisão cria uma geração posterior à
revogação e fecha a admissão antiga. Com a geração atual e a mesma
concessão ativa, uma repetição retorna o registro existente.

A listagem por perfil devolve metadados da concessão atual. A
resolução guarda perfil, revisão, digest e geração. Na leitura do
texto, uma consulta confirma todos esses campos no mesmo snapshot.
O anexo leva a referência, o perfil e a marca
`untrusted_skill_text`. A integração com a sessão autenticada,
as rotas HTTP e a política de contexto pertencem aos lotes
posteriores. As funções do store recebem o papel e o perfil do
chamador confiável e recusam o modo legado.
[Contrato e limites](skills-contract.md)

## Migração e restauração

Finalize as instâncias anteriores do servidor e dos workers antes de
abrir uma base com o novo binário. A migração roda em transação
imediata e adiciona as tabelas de skills. O comando de backup reconhece
esquemas de 1 a 8. O teste migra uma base v7 com um workflow aberto, um
checkpoint, eventos e memória. Ele continua a execução após a
migração. O ensaio de backup restaura uma concessão já revogada,
preserva sua geração e verifica a recusa da admissão com geração
anterior.

Restaurar um snapshot anterior recupera o estado de autorização
daquele momento. A implantação com API deve reconciliar revogações
posteriores antes de disponibilizar perfis a partir desse snapshot.
[Backup](../../src/backup.rs)

## Evidência executável

| Ensaio | Resultado verificado |
|---|---|
| Pacote e digest | O Rust reproduz o vetor SHA-256 do contrato. Campos desconhecidos ou duplicados, identificador inválido, texto acima do limite e Unicode inválido são recusados. |
| Publicação | Um digest divergente ou revisão antiga impede publicação. Em duas conexões, há um vencedor na disputa de cadastro e um na disputa de publicação. |
| Concessões | A revisão precisa estar publicada. Duas conexões concorrendo com a mesma geração produzem uma concessão. Uma revisão publicada posteriormente preserva as concessões anteriores até alteração explícita. |
| Escopo | Acesso cruzado, papel legado e referência divergente são recusados. O catálogo contém metadados. O conteúdo admitido vem marcado como texto de confiança limitada. |
| Auditoria e recuperação | Uma falha induzida na escrita do evento reverte a revogação. Em backup posterior à revogação, a geração revogada segue bloqueada, inclusive depois de reconceder a mesma revisão. |
| Compatibilidade | A base v7 conserva memória, eventos e checkpoint de workflow, e aceita uma skill após a migração. |

Reproduza os sete casos com `cargo test --locked --test durable skills::`.
O lote anterior também verificou a proposta de migração em uma cópia
descartável de um backup v7 enquanto a CI aguardava runner. Os casos
deste lote exercitam o store Rust e o SQLite reais. A operação usa o
provedor local de armazenamento e registra zero chamadas a modelos.
[Testes de integração](../../tests/durable/skills.rs) ·
[Implementação](../../src/skills.rs)

## Retomada

`F1-SKILLS-API` liga o registro à identidade local. A aceitação exige
rotas de revisão, publicação, concessão e revogação para operador,
catálogo e leitura por perfil, revalidação de sessão e geração na
leitura, trilha protegida e testes HTTP de recusa por escopo e logout.
