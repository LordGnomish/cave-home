# Lists: what to buy, what to do

Your home can keep lists for everybody in it. Someone writes something down, and
the others see it; whoever has bought it ticks it off. Your rules can write into a
list as well.

Lists stand in `configuration.yaml`, in the data folder of your home:

```yaml
todo:
  - name: Shopping
  - name: Things to do
```

`Shopping` is `todo.shopping` in your rules, and `Things to do` is
`todo.things_to_do`. The state is how many entries are left.

## The page

At the top of the page of your home there is a link to each list. On its page there
is a field for one more entry. Press an entry to tick it off, and press it once more
to put it back; the cross takes it out. What is on the list already is not written
down twice. The page does not change by itself: load it again to see what the others
have written since.

## Rules

This one writes down the tablets for the dishwasher when somebody presses the button
next to the empty box:

```yaml
automation:
  - alias: Dishwasher tablets run out
    triggers:
      - trigger: state
        entity_id: input_button.tablets_empty
    actions:
      - action: todo.add_item
        target:
          entity_id: todo.shopping
        data:
          item: Dishwasher tablets
```

| Action | |
| ------ | --- |
| `todo.add_item` | writes down an `item`. More about it can be in `description`, and until when in `due_date` or `due_datetime` |
| `todo.update_item` | changes the `item` with this name: `rename` gives it another one, `status` is `completed` or `needs_action`, and the fields from above change what they say. With nothing behind the field it is taken away |
| `todo.remove_item` | takes out one `item` or several |
| `todo.remove_completed_items` | takes out everything that is ticked off |
| `todo.get_items` | tells a rule what is in the list, all of it or only one `status` |

They are those of Home Assistant 2026.12.3, so rules from there work here.

## Where the lists are

Each list is a file in the data folder of your home, `lists/shopping.json` for
`Shopping`, and it is in the copies of your home. When you take a list out of the
settings, the file stays, and with the same name the list is there again. With
another name it is another list: give the file the new name, too, while your home is
stopped.

## If something is missing

`sudo journalctl -u cave-home` says when your home cannot read the file of a list.
It leaves the file as it is then, and the list is not available until you have put
the file right and have started your home again. The other lists go on.
