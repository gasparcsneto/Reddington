# Retenção de memória na API local

O endpoint existente `PUT /api/memory/{profile}/{key}` aceita
`retention` como política opcional. Um login de perfil pode definir
ou limpar o prazo no próprio perfil. Um login de operador usa a
permissão de memória já disponível para esse papel. A gravação de
política revalida a sessão sob a barreira de identidade e confere sua
vigência após obter a transação SQLite.
[Handler](../../src/main.rs) · [Identidade](../../src/identity.rs)

| Campo `retention` | Efeito |
| --- | --- |
| Ausente | Preserva o prazo de uma nota vigente. Uma chave nova recebe memória válida até exclusão. O corpo legado com apenas `value` continua disponível. |
| `{"mode":"until","expires_ms":1800000000000}` | Define um instante UTC futuro em milissegundos, limitado a 365 dias do servidor. Reenviar o mesmo instante preserva o limite. |
| `{"mode":"until_deleted"}` | Retira o prazo, com a mesma autorização de escrita. |

O formato rejeita `null`, discriminadores desconhecidos, tipos
inválidos e campos adicionais com `422`. Prazos fora da janela
recebem `400`. A sessão ausente em instalação autenticada recebe
`401`. Operação fora do perfil e tentativa explícita de usar
retenção no modo legado recebem `403`. O GET e o PUT incluem
`expires_ms` quando a nota tem prazo. GET e DELETE retornam
`404` após a expiração. As admissões e os recibos seguem a política
do store SQLite.
[Formato](../../src/agent.rs) · [Store](profile-memory-retention-store.md)

## Coleta pelo servidor

O processo HTTP inicia o coletor no startup e executa um lote por
intervalo de 60 segundos. O lote remove até 128 notas vencidas na
ordem de prazo, perfil e chave. Um tick perdido é ignorado, e uma
falha de SQLite permite nova tentativa no próximo intervalo. Os
logs de coleta registram apenas a contagem de remoções ou a categoria
de falha. O servidor interrompe o agendamento na saída. A coleta roda
também com `REDDINGTON_WORKER=external` e permanece no processo HTTP.

## Verificação

`python3 tests/memory_retention_api_smoke.py`, após
`cargo build --locked`, usa perfis sintéticos em loopback e confirma
os modos do PUT, a preservação do prazo, a fronteira de acesso e o
replay do recibo. O ensaio reinicia o processo HTTP em modo worker
externo, verifica a remoção das primeiras 128 notas de uma fila
maior e observa a limpeza do lote restante no segundo startup.
Um teste Rust do mesmo coletor usa um intervalo curto para verificar
que um tick posterior recolhe outra nota.
[Ensaio HTTP](../../tests/memory_retention_api_smoke.py) ·
[Evidência](evidence/profile-memory-retention-api.json)

O próximo lote liga consulta e edição de prazo às ações de memória
do Studio e verifica os dois tamanhos de tela.
