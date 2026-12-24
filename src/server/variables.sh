#!/usr/bin/env bash
set -euo pipefail

variables=/var/lib/goshen/apps/$1/variables
[[ ! -f $variables ]] || cat "$variables"
