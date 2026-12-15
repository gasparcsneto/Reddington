# Supervisor local de rotinas

O processo HTTP pode planejar ocorrências de rotinas com
`REDDINGTON_ROUTINE_PROFILES`. Informe uma lista separada por
vírgulas com até 16 perfis distintos cadastrados em
`REDDINGTON_AUTH_FILE`. O recurso fica desativado quando a lista
está ausente ou vazia. Um perfil desconhecido ou uma lista
inválida impede a inicialização para evitar ativação parcial.
Para mudar a lista, reinicie o processo com a nova configuração.

```sh
export REDDINGTON_ROUTINE_PROFILES=meu-perfil,outro-perfil
```

O supervisor fica junto ao servidor HTTP, incluindo quando
`REDDINGTON_WORKER=external`. O comando separado `worker`
continua responsável apenas pela fila normal de workflows. A
lista do supervisor vem da configuração local do servidor. A
sessão de membro continua necessária para configurar ou
consultar a agenda pelo HTTP.
[Identidade local](identity.md) · [API](profile-routines-api.md)

## Cadência e limites

O supervisor percorre os perfis em ordem de chave. Uma consulta
de leitura verifica primeiro se há rotina vencida. O processamento
reconfere essa condição dentro da transação de escrita, de modo
que duas instâncias que compartilhem o banco não dupliquem os
registros. A atualização da agenda entre as consultas pode ficar
para a próxima passagem. Cada perfil tem seu próprio lote de até
32 rotinas. A passagem não faz chamadas de rede, a modelos ou a
ferramentas.

| Resultado da passagem | Intervalo para a próxima |
| --- | --- |
| Todos os perfis processados e nenhum lote cheio | 1 segundo |
| Pelo menos um lote cheio e nenhuma falha | 25 milissegundos |
| Falha em pelo menos um perfil | 250 ms, dobrando até 8 s nas falhas consecutivas |

As pausas usam o relógio monotônico do Tokio. Os horários da
agenda usam UTC do servidor. Na falha de um perfil, os demais
perfis da mesma passagem ainda são consultados. O intervalo
progressivo aplica-se à passagem inteira. Um log fixo registra
a falha sem incluir nomes de perfis, dados ou SQL. A primeira
passagem posterior sem falhas volta à cadência normal. Uma
tolerância menor que a cadência e a contenção no banco podem
resultar em uma ocorrência atrasada ou perdida conforme a
política da rotina.
[Supervisor Rust](../../src/profile_routines_supervisor.rs)

## Recuperação e validação

O snapshot SQLite mantém os cursores mesmo quando o processo
encerra. No próximo início, o supervisor volta à agenda
persistida. O store grava cada decisão, o recibo e o cursor na
mesma transação. Uma falha antes do commit reverte o lote. Um
lote já gravado não produz outro recibo para o mesmo horário.
Uma escrita em andamento no encerramento pode chegar ao commit
de forma atômica.

Quatro testes Rust cobrem configuração, cadência, limite de
lote, escopo, consulta ociosa sob um writer SQLite, falha de
auditoria e reabertura do banco. O teste de processo inicia o
servidor HTTP em loopback com relógio real e uma fixture
SQLite de horários vencidos. Ele verifica a desativação por
padrão, a geração do recibo apenas para o perfil da lista e a
retomada sem duplicatas. O teste confirma que nenhum workflow,
turno, delegação ou efeito foi criado. A entrega de ocorrências
fica para um contrato próprio.
[Teste de processo](../../tests/profile_routines_supervisor_smoke.py) ·
[Evidência](evidence/profile-routines-supervisor.json) ·
[Checkpoint](../rades/profile-routines-supervisor-state.json)
