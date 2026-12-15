# Objetivos persistentes por perfil

A Continuidade 061 especifica o registro de objetivos locais em
SQLite. Um objetivo contém a definição, o critério de conclusão, o
estado e a revisão. Um membro autenticado do perfil registra cada
transição. Ativar um objetivo registra a intenção de trabalhar nele.
A execução de prompts, ferramentas, workflows e agendamentos depende
de contratos próprios de autorização, orçamento e recuperação.

O inventário já registrava o comportamento delimitado dos objetivos
do Hermes v1.0.3 no SHA
`0d1146454c1f98757ec420f14ab480c29dc8367e`. O contrato do
Reddington adota estado por perfil, conclusão explícita e revisão
otimista. O modelo executável foi escrito de forma independente.
[Auditoria Hermes](../../audit/hermes/README.md) ·
[Matriz HE-027](../../audit/feature-parity/matrix.csv)

## Escopo e dados

O servidor deriva perfil, conta e validade da sessão da identidade
autenticada. Acesso ao conteúdo e à trilha do objetivo requer um
login vigente do perfil correspondente. Os membros autorizados
desse perfil podem continuar o mesmo objetivo em outra sessão,
inclusive após reinício. Uma conta operadora tem atribuições de
administração e fica fora desse acesso de perfil. A associação ao
perfil vem da configuração do servidor. A requisição não concede
acesso por conta, perfil ou sessão que declare em seu corpo.
[Identidade local](identity.md)

| Campo | Contrato |
| --- | --- |
| Chave | Única no perfil, com 1 a 64 caracteres ASCII alfanuméricos, hífen ou sublinhado. |
| Título | Texto em uma linha, de até 160 bytes UTF-8. |
| Critério | Texto de até 2.048 bytes UTF-8. LF e tabulação são aceitos. |
| Estado | `draft`, `active`, `paused`, `completed` ou `cancelled`. A criação começa em `draft`. |
| Revisão | Inteiro de 1 a 2⁵³−1. Cada comando aceito incrementa a revisão uma vez. Alcançar o limite encerra as mutações. |
| Horários | Milissegundos UTC do servidor. A revisão estabelece a ordem de eventos. `updated_ms` usa o maior valor entre a hora recebida e a última hora persistida. |

Título e critério exigem texto não vazio fora dos espaços ASCII
e recusam controles C0/C1, com as exceções indicadas. O conteúdo
é apresentado como texto. O armazenamento pode manter um ID
interno opaco e uma referência privada à conta autenticada para
auditoria. O usuário fornece a chave lógica, o título e o critério.
A criação em chave existente retorna conflito. Um cliente que
perca a resposta consulta a chave no mesmo perfil para recuperar
o registro confirmado.

## Comandos

Cada mutação recebe a revisão esperada como inteiro JSON e tem
um envelope estrito. Após validar a autoridade, o armazenamento
resolve a chave dentro do perfil e compara a revisão. Uma revisão
antiga retorna conflito sem aplicar o comando.

| Comando | Origem | Destino ou efeito |
| --- | --- | --- |
| `revise` | `draft`, `paused` | Atualiza título e critério juntos, preservando o estado. |
| `activate` | `draft`, `paused` | `active`. |
| `pause` | `active` | `paused`. |
| `complete` | `active` | `completed`, com confirmação explícita `confirmed: true`. |
| `cancel` | `draft`, `active`, `paused` | `cancelled`. |

A conclusão é declarada pelo titular da sessão autenticada após
revisar o critério. O booleano comprova que o cliente pediu essa
transição. Estados terminais conservam a revisão final. Um novo
ciclo usa outra chave. Alterar a definição de um objetivo ativo
exige pausar, revisar e reativar. O primeiro comando válido que
confirma a revisão concorrente prevalece.

## Consistência e recuperação

Cada comando abre uma transação curta de escrita, revalida a
autoridade viva, resolve a chave no perfil, verifica a revisão,
altera o estado e insere o evento. A resposta sai após o commit.
Uma falha antes do commit reverte tanto o estado quanto o evento.
Consultas que devolvam estado e eventos juntos usam o mesmo
snapshot SQLite.

A trilha interna registra ID opaco do objetivo, revisão, comando
enumerado, estado resultante, horário e referência interna à
conta. A projeção pública para o próprio perfil inclui apenas
revisão, comando, estado e horário e deve ter paginação limitada.
Título, critério, chave informada, token e nonce de login ficam
fora dos eventos e logs. O banco de objetivos contém conteúdo
privado. Cópias gerenciadas ficam sob as mesmas restrições de
acesso do banco e devem restaurar objetivos e eventos juntos.

Após reiniciar o servidor, um novo login válido recupera a última
revisão confirmada do perfil. `active` conserva o estado registrado
e não cria uma reserva ou tarefa. A recuperação consulta a chave e
a revisão antes de reapresentar qualquer comando. Uma futura fila
vai referenciar a revisão que autorizou seu trabalho e validar
seu próprio prazo, orçamento e aprovação.

## Aceitação

| Caso | Evidência no modelo SQLite |
| --- | --- |
| Autoridade | Duas contas do mesmo perfil recuperam o objetivo. Outro perfil e operador são recusados. Login substituído perde acesso. |
| Estado | O percurso edição, ativação, pausa, revisão e conclusão preserva a revisão. Cancelamento é terminal. |
| Concorrência | Dois escritores com a mesma revisão disputam ativação e cancelamento. Apenas um evento novo é confirmado. |
| Recuperação | Uma falha injetada na gravação do evento reverte a transição. Reabrir o arquivo mostra o último estado confirmado. |
| Auditoria | A projeção contém campos fixos. A hora do evento não regride durante um ajuste de relógio. |
| Entrada | Chaves, campos, limites de bytes, comandos, revisões e confirmação são validados com valores sintéticos. |

O modelo usa SQLite em arquivo e conexões independentes. A próxima
tarefa implementa o esquema e as operações no store Rust. A integração
com a autoridade de sessões, as rotas paginadas e o Studio serão
validadas em seus incrementos.
[Modelo executável](../../tests/test_profile_goals_contract.py) ·
[Evidência](evidence/profile-goals-contract.json) ·
[ADR](../decisions/0014-profile-goals.md)
