# Entrega local de rotinas no supervisor

O supervisor de rotinas do processo HTTP planeja horários
e consome pendências de entrega para os perfis explicitamente
incluídos em `REDDINGTON_ROUTINE_PROFILES`. Com a lista vazia,
o supervisor fica desativado. A configuração local e uma
concessão válida por rotina são condições distintas para
publicar na caixa SQLite do perfil.
[Configuração do supervisor](profile-routines-supervisor.md) ·
[Concessões, estados e caixa](profile-routines-delivery-store.md)

## Passagem e recuperação

Para cada perfil permitido, o supervisor consulta rotinas
vencidas e processa até 32. Em seguida consulta pendências
e processa até 32. A consulta de cada etapa é somente
leitura. Ela permite dormir sem tomar o lock de escrita
do SQLite quando a fila está vazia. Cada etapa usa sua própria
transação para o lote. Assim, uma falha de entrega preserva
as ocorrências já registradas. Uma falha de planejamento
ainda permite encerrar entregas previamente registradas na
mesma passagem. O supervisor percorre os demais perfis após a
falha de um deles.

A cadência existente usa um segundo ocioso, 25 ms quando
algum lote atinge o limite, e espera de 250 ms a 8 s após
falhas consecutivas. A primeira passagem bem-sucedida
reinicia a espera progressiva. A mensagem de falha é fixa
e omite o perfil, o erro SQLite e dados da rotina.

Quando o processo reinicia, volta a consultar as pendências
persistidas. A lista de perfis é reaplicada a cada início.
O consumidor revalida a concessão e a revisão da rotina
dentro da transação de publicação. Uma pendência de geração
revogada é encerrada como `revoked`. A concessão ainda
válida só publica se corresponder à revisão de origem.
A transação SQLite grava a decisão e um único item da caixa
do próprio perfil. Os workflows, turnos, ferramentas e
transportes ficam fora da execução desse consumidor.
[Implementação do supervisor](../../src/profile_routines_supervisor.rs)

## Validação

Dois testes Rust novos verificam limites por etapa, inatividade
sob um lock de escrita concorrente e publicação de pendências
anteriores mesmo após falha de captura. Os seis testes do
módulo do supervisor também exercitam a cadência e a retomada
dos cursores.

O teste de processo em loopback cadastra agendas pela API de
rotinas. Concessões e pendências selecionadas são fixtures
SQLite, pois o gerenciamento de concessões via HTTP é o
próximo incremento. O processo real registra uma ocorrência
nova, encontra uma falha induzida de publicação e registra
apenas a mensagem fixa. Ao reiniciar após a remoção da falha,
publica a pendência válida sem duplicação, preserva silêncio
e revogação e deixa intocado o perfil fora da lista. A
inclusão explícita desse segundo perfil em outro reinício
permite a entrega remanescente.
[Teste de processo](../../tests/profile_routine_delivery_runtime_smoke.py) ·
[Evidência](evidence/profile-routines-delivery-runtime.json) ·
[Checkpoint](../rades/profile-routines-delivery-runtime-state.json)
