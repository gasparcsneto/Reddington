# Rotas ICM no Studio

O perfil que usa o provedor local com verificação de contexto pode
selecionar uma rota de tarefa já configurada. O mesmo catálogo autenticado
de modelos informa sua tarefa, limite em bytes e tipos de fonte usados.
A listagem omite chaves de memória, referências de skills, digests e
rotas de outros perfis.

A seleção substitui os anexos manuais somente no turno roteado. O modo
manual volta a mostrar os campos existentes. Uma seleção explícita de
memória compartilhada usa o fluxo de autorização anterior. O clique em
**Send turn** continua sendo a única ação que envia o prompt. O servidor
verifica o perfil, a geração da autorização e o orçamento de anexos na
admissão. Uma autorização revogada pode tornar uma rota configurada
indisponível para um turno novo.

O recibo gravado em SQLite mostra a tarefa e os bytes de anexos usados.
O perfil pode recuperar o recibo por chave após autenticar-se novamente.
O formato do recibo, o registro e as verificações de acesso pertencem
ao pipeline existente. A exibição de datas reutiliza o formatador UTC
existente, inclusive nos turnos manuais e compartilhados.

## Verificação

A API testou o escopo do catálogo e a ausência de seletores privados.
Chromium verificou 1440×900 e 390×844, escolha via teclado, retorno ao
modo manual, bloqueio após revogação, isolamento entre perfis e reabertura
do recibo. O teste do Studio usou um provedor simulado em loopback. Em
cada viewport o turno autorizado usou 57 bytes de conteúdo sintético.

[Resultados](evidence/icm-route-discovery.json) ·
[Estado do RADES](../rades/icm-route-discovery-state.json)
