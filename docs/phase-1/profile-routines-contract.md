# Contrato de rotinas por perfil

A rotina pertence a um perfil e descreve quando uma ocorrência
deve ser registrada. O primeiro recorte cobre configuração manual
e planejamento durável. Uma ocorrência é um registro inerte com
horário e revisão. Qualquer consumo futuro terá autorização,
contrato de entrega e recuperação próprios.
[ADR 0016](../decisions/0016-profile-routines.md)

## Autoridade e mudanças

O perfil deriva da sessão de membro vigente. A chave é única no
perfil e pode ser reutilizada em outro perfil. Sessões revogadas,
operadores, implantações sem sessão de perfil e membros de outro
perfil não têm autoridade sobre essa rotina. As regras de sessão
e chaves seguem o contrato de objetivos por perfil.
[Escopo de objetivos](profile-goals-contract.md)

A criação registra uma rotina pausada na revisão 1. A rotina pausada
aceita `replace` para substituir título e agenda ou `enable` para
habilitá-la. `pause` é válido para uma rotina habilitada, mesmo
quando a agenda se esgotou. Todo comando exige a revisão esperada.
A mudança e seu evento de configuração são atômicos. O evento
interno identifica ator, revisão, comando e horário. Uma consulta
ao histórico pelo perfil deve usar projeções de campos fixos e
paginação. O cálculo de ocorrências avança o cursor sob a revisão
corrente. Apenas os comandos manuais incrementam essa revisão.

O planejador interno recebe a lista de perfis habilitados pela
configuração do servidor e amostra o relógio do servidor a cada lote.
O fim da sessão que habilitou a rotina não altera a agenda persistida.
A remoção do perfil da configuração do planejador impede novas
ocorrências. A sessão do membro é necessária para ler ou mudar a
rotina, incluindo sua pausa.

## Horário e limites

| Campo | Regra |
| --- | --- |
| Título | De 1 a 160 bytes UTF-8, com as regras de texto do perfil |
| Âncora | Inteiro UTC em milissegundos, de 0 a 253402300799999 |
| Intervalo | Ausente para ocorrência única. De 60.000 a 31.536.000.000 ms para repetição |
| Tolerância | De 0 a 60.000 ms. Padrão de 60.000 ms |
| Política de atraso | `skip` por padrão ou `coalesce_latest` |
| Recuperação por atraso | Atraso inclusivo de até 24 horas para `coalesce_latest` |
| Revisão | Inteiro positivo até 9.007.199.254.740.991 |
| Lote de planejamento | De 1 a 32 rotinas de um perfil, ordenadas por próximo horário e chave ASCII |

Os horários recorrentes são `âncora + n × intervalo`, com
`n >= 0`. Ao habilitar, o primeiro horário elegível é igual ou
posterior ao maior valor entre o horário do servidor, o horário
do último comando e um milissegundo após o último horário
considerado. Um comando de pausa limpa o próximo horário. A
substituição conserva o último horário considerado. Voltar o
relógio ou reabilitar após uma pausa não reabre horários já
processados. Os horários anteriores à nova habilitação ficam
fora da janela elegível. Uma agenda única habilitada depois da
âncora fica esgotada. Uma agenda única habilitada no instante da
âncora é elegível. Esgotamento é a projeção de rotina habilitada
sem próximo horário, inclusive quando o próximo cálculo excederia
o limite UTC.

O planejador considera todos os horários já vencidos a partir
do cursor e calcula sua quantidade por aritmética de inteiros.
Registra no máximo uma ocorrência por rotina no lote. Somente
o horário vencido mais recente pode gerá-la:

| Condição do horário mais recente | Decisão |
| --- | --- |
| Atraso dentro da tolerância, inclusive | `scheduled` |
| Atraso acima da tolerância e de até 24 h, com `coalesce_latest` | `catch_up` |
| Demais casos | `skipped` |

Os horários anteriores da mesma janela são contabilizados como
perdidos. O cursor avança após o último horário considerado,
independentemente da decisão. A âncora mantém a fase da repetição
quando o planejador volta de uma interrupção.

## Durabilidade e histórico

Uma transação de escrita cobre a seleção do lote, o avanço do
cursor, a decisão e a ocorrência quando aplicável. Uma falha em
qualquer inserção reverte o lote. O índice de unicidade
`(id interno da rotina, horário agendado)` independe da revisão.
A decisão guarda revisão, primeiro e último horários considerados,
contagem total, contagem perdida, disposição e horário de registro.
O recibo guarda revisão, horário agendado, tipo e horário de
registro. As duas projeções excluem campos de ator, conteúdo livre
e dados de execução. Uma segunda conexão relê o estado após o
commit. Um processo reiniciado volta ao cursor persistido. A
unicidade cobre o registro SQLite. Efeitos externos teriam
garantias próprias.

## Aceitação e sequência

| Caso | Verificação no modelo SQLite |
| --- | --- |
| Autoridade | Perfis cruzados e operador recusados. Revogar uma sessão bloqueia a leitura e conserva a agenda habilitada |
| Configuração | Pausa, substituição e habilitação exigem revisão vigente |
| Aritmética | Intervalos preservam fase. Uma janela de 100.001 horários gera uma decisão com contagem exata |
| Fronteiras | Tolerância e 24 h inclusivas. Agenda única tardia se esgota. A data máxima não volta ao início da faixa |
| Interrupção | Pausa, revisão de agenda e relógio regressivo preservam o limite processado |
| Escrita concorrente | Duas conexões independentes e a reabertura em disco preservam a unicidade da decisão e da ocorrência |
| Falha de auditoria | Campos e registros das duas rotinas voltam ao estado anterior antes de repetir o lote |
| Previsibilidade | Lote de 32, ordem de empates estável e projeções de recibo com campos fixos |

Os dez testes são executáveis com Python e SQLite, com perfis e
relógios sintéticos. A próxima tarefa implementa o store Rust e
valida migração, backup e paginação. A integração posterior dá
ao supervisor local um relógio e à API os comandos manuais
autenticados. Calendários civis, fusos com horário de verão e
execução de agentes ou ferramentas ficam para contratos próprios.
[Modelo e testes](../../tests/test_profile_routines_contract.py) ·
[Evidência local](evidence/profile-routines-contract.json)

A referência de pesquisa foi Hermes Agent v1.0.3 no SHA
`0d1146454c1f98757ec420f14ab480c29dc8367e`. HE-025 já tinha
evidência experimental delimitada de identidade de ocorrência e
reinício. A Continuidade 069 reutilizou a evidência existente e
testou o contrato próprio do Reddington. A entrega autônoma de
HE-026 continua pendente.
[Matriz de paridade](../../audit/feature-parity/matrix.csv) ·
[Evidência upstream de ocorrências](https://github.com/NousResearch/hermes-agent/blob/0d1146454c1f98757ec420f14ab480c29dc8367e/tests/cron/test_scheduled_occurrence.py)
