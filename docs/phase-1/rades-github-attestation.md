# Atestação do candidato e inventário de PRs no RADES

O handoff lê o PR candidato diretamente, confirma que está
aberto em rascunho e consulta a CI da revisão exata. A autoridade
continua vinculada à diretriz permanente do proprietário. O
inventário de PRs abertos usa GraphQL paginado e solicita somente
os números dos PRs. O candidato precisa aparecer nesse
inventário antes de uma reserva.

A consulta inicial usa o endpoint do PR. Antes de conceder o lease local, o RADES volta a conferir o
rascunho, a branch, o SHA e a CI do candidato. A intenção de reserva e a disputa pela referência
GitHub continuam sob o controle determinístico do RADES.
[Handoff](../../rades/handoff.py) ·
[Política de continuidade](../rades/continuity-policy.md)

## Recuperação da consulta

No PR #103, a consulta REST paginada excedeu o limite de 15
segundos depois de o SQLite já ter registrado sucesso da CI. O
handoff seguinte recuperou a atestação e fez uma única reserva.
O novo teste reproduz essa falha após o sucesso e verifica que
a tentativa seguinte lê a mesma linha, sem nova consulta de
espera nem consumo de tentativa de implementação.

A consulta GraphQL enumerou 104 PRs abertos distintos no
repositório, passando pelo segundo cursor. O recorte evita
transferir corpos de PRs para montar um inventário de números.
Os testes também cobrem rascunho ausente, autoridade inválida e
CI de um SHA diferente.
[Evidência](evidence/rades-github-attestation.json)
