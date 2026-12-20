import { useRef, useState, type ClipboardEvent, type ComponentType } from "react";
import { Command } from "cmdk";
import { Check, ChevronDown, Search } from "lucide-react";
import PhoneInput, { getCountries, getCountryCallingCode, parsePhoneNumber, type Country } from "react-phone-number-input";
import flags from "react-phone-number-input/flags";
import "react-phone-number-input/style.css";
import { Button } from "@/components/ui/button";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";

const supportedCountries = new Set(getCountries());

export function browserCountry(): Country | undefined {
  for (const locale of navigator.languages.length ? navigator.languages : [navigator.language]) {
    try {
      const region = new Intl.Locale(locale).maximize().region as Country | undefined;
      if (region && supportedCountries.has(region)) return region;
    } catch { /* Try the next browser language. */ }
  }
  return undefined;
}

type CountryOption = { value?: Country; label: string; divider?: boolean };
type CountrySelectProps = {
  value?: Country;
  options: CountryOption[];
  onChange: (country?: Country) => void;
  iconComponent: ComponentType<{country?: Country; label?: string}>;
  disabled?: boolean;
  readOnly?: boolean;
};

function countryLabel(option: CountryOption) {
  return option.value ? `${option.label} (+${getCountryCallingCode(option.value)})` : option.label;
}

function CountrySelector({value,options,onChange,iconComponent:Icon,disabled,readOnly}: CountrySelectProps) {
  const [open,setOpen]=useState(false);
  const selecting=useRef(false);
  const selected=options.find(option=>!option.divider&&option.value===value);
  const label=selected ? countryLabel(selected) : "International";
  function select(option: CountryOption) {
    selecting.current=true;
    setOpen(false);
    onChange(option.value);
  }
  return <Popover open={open} onOpenChange={setOpen}>
    <PopoverTrigger asChild>
      <Button type="button" variant="ghost" disabled={disabled||readOnly} className="phone-country-trigger" aria-label={`Country code: ${label}`}>
        <span className="phone-country-flag" aria-hidden="true"><Icon country={value} label={selected?.label}/></span>
        <ChevronDown aria-hidden="true"/>
      </Button>
    </PopoverTrigger>
    <PopoverContent align="start" sideOffset={6} className="phone-country-popover p-0" aria-label="Select country code"
      onCloseAutoFocus={event=>{if(selecting.current){event.preventDefault();selecting.current=false;}}}>
      <Command label="Country codes" className="phone-country-command">
        <div className="phone-country-search"><Search aria-hidden="true"/><Command.Input placeholder="Search countries" aria-label="Search countries" autoFocus/></div>
        <Command.List className="phone-country-list">
          <Command.Empty className="phone-country-empty">No matching countries.</Command.Empty>
          <Command.Group>
            {options.filter(option=>!option.divider).map(option=><Command.Item key={option.value||"international"} value={countryLabel(option)} keywords={option.value?[option.value,getCountryCallingCode(option.value)]:[]} onSelect={()=>select(option)} className="phone-country-option">
              <span className="phone-country-flag" aria-hidden="true"><Icon country={option.value} label={option.label}/></span>
              <span>{countryLabel(option)}</span>
              {option.value===value&&<Check className="phone-country-check" aria-label="Current country"/>}
            </Command.Item>)}
          </Command.Group>
        </Command.List>
      </Command>
    </PopoverContent>
  </Popover>;
}

export function PhoneNumberField({id,value,onChange,required,invalid}:{id:string;value:string;onChange:(value:string)=>void;required?:boolean;invalid?:boolean}) {
  const [initialCountry]=useState(browserCountry);
  const countryRef=useRef(initialCountry);
  return <PhoneInput id={id} defaultCountry={initialCountry} international countryCallingCodeEditable={false} countrySelectComponent={CountrySelector} flags={flags}
    value={value||undefined} onChange={number=>onChange(number||"")} onCountryChange={country=>{countryRef.current=country;}}
    numberInputProps={{"aria-invalid":invalid||undefined}}
    placeholder="Phone number" required={required} autoComplete="tel" onPaste={(event:ClipboardEvent<HTMLInputElement>)=>{
      const pasted=event.clipboardData.getData("text").trim();
      const parsed=parsePhoneNumber(pasted,countryRef.current);
      if(parsed?.isPossible()) {event.preventDefault();onChange(parsed.number);}
    }}/>
}

export function normalizedPhone(value:string) {
  const parsed=parsePhoneNumber(value);
  return parsed?.number || value;
}
